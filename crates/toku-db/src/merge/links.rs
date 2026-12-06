//! Relationship merging (#286): a book's author links and identifiers, shelves, and shelf
//! memberships.
//!
//! Each op records the last write to one link (`sync_links`, last writer wins by version), and
//! the visible rows are derived from that state, so they come out the same whatever order the
//! ops arrived in:
//!
//! - **Author links** (`book_authors`): one per book, role, and author name.
//! - **Identifiers**: a normalized ISBN (`isbns`) or a Goodreads id (`books.goodreads_id`)
//!   belongs to one book: among the books linking it, a live one before a deleted one, then the
//!   newest link.
//! - **Shelves**: by name; a delete hides the shelf's earlier memberships for good.
//! - **Memberships** (`book_shelves`): shown while the link is present, the shelf exists and
//!   isn't smart, and the link is newer than the shelf's last delete.

use rusqlite::{OptionalExtension, params};
use toku_core::Isbn;
use toku_core::merge::MergeOutcome;
use toku_core::sync::{OpType, SyncOp};
use uuid::Uuid;

use super::MergeEngine;
use crate::DbError;
use crate::sync_state::{self, Link, Version};

const AUTHOR: &str = "book_author";
const IDENTIFIER: &str = "book_identifier";
const SHELF: &str = "shelf";
const SHELF_CREATED: &str = "shelf_created";
const MEMBERSHIP: &str = "shelf_book";

/// The link key of a book's author: role and exact name.
pub(crate) fn author_key(role: &str, name: &str) -> String {
    format!("{role}\u{1f}{name}")
}

/// The link key of an identifier: scheme and value (`isbn:9780441172719`, `goodreads:3`).
pub(crate) fn identifier_key(scheme: &str, value: &str) -> String {
    format!("{scheme}:{value}")
}

fn rejected(reason: &str) -> MergeOutcome {
    MergeOutcome::Rejected {
        reason: reason.to_string(),
    }
}

fn text<'a>(obj: &'a serde_json::Map<String, serde_json::Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(|v| v.as_str())
}

impl MergeEngine<'_> {
    // -----------------------------------------------------------------------
    // Author links
    // -----------------------------------------------------------------------

    pub(super) fn merge_book_author(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let book_id = op.entity_id.to_string();
        let Some(obj) = Self::fields(op) else {
            return Ok(rejected("author link op missing fields"));
        };
        let Some(name) = text(obj, "name").map(str::trim).filter(|n| !n.is_empty()) else {
            return Ok(rejected("author link op missing name"));
        };
        let role = text(obj, "role").unwrap_or("author");
        if !self.exists("book", &book_id)? {
            return Ok(Self::deferred("book", &book_id));
        }
        let present = op.op_type != OpType::Delete;
        let value = serde_json::json!({
            "name": name,
            "sort_name": text(obj, "sort_name"),
            "role": role,
            "position": obj.get("position").and_then(|v| v.as_i64()).unwrap_or(0),
        })
        .to_string();
        let key = author_key(role, name);
        if !sync_state::advance_link(
            self.db,
            AUTHOR,
            &book_id,
            &key,
            &Version::of(op),
            &op.device_id,
            present,
            Some(&value),
        )? {
            return Ok(MergeOutcome::Skipped {
                reason: "a newer write holds this author link",
            });
        }
        self.show_author(&book_id, role, name, present, &value)?;
        self.upsert_provenance(&book_id, "authors", &op.hlc.to_canonical())?;
        self.refresh_search_text(&op.entity_id)?;
        Ok(MergeOutcome::Applied)
    }

    fn show_author(
        &self,
        book_id: &str,
        role: &str,
        name: &str,
        present: bool,
        value: &str,
    ) -> Result<(), DbError> {
        let existing: Option<String> = self
            .db
            .conn
            .query_row(
                "SELECT ba.author_id FROM book_authors ba JOIN authors a ON a.id = ba.author_id
                 WHERE ba.book_id = ?1 AND ba.role = ?2 AND a.name = ?3",
                params![book_id, role, name],
                |r| r.get(0),
            )
            .optional()?;
        if !present {
            if let Some(author_id) = existing {
                self.db.conn.execute(
                    "DELETE FROM book_authors WHERE book_id = ?1 AND author_id = ?2 AND role = ?3",
                    params![book_id, author_id, role],
                )?;
            }
            return Ok(());
        }
        let value: serde_json::Value =
            serde_json::from_str(value).map_err(|e| DbError::InvalidOperation(e.to_string()))?;
        let sort_name = value.get("sort_name").and_then(|v| v.as_str());
        let position = value.get("position").and_then(|v| v.as_i64()).unwrap_or(0);
        let author_id = match existing {
            Some(id) => {
                self.db.conn.execute(
                    "UPDATE authors SET sort_name = ?1 WHERE id = ?2",
                    params![sort_name, id],
                )?;
                id
            }
            None => {
                let id = Uuid::now_v7().to_string();
                self.db.conn.execute(
                    "INSERT INTO authors (id, name, sort_name) VALUES (?1, ?2, ?3)",
                    params![id, name, sort_name],
                )?;
                id
            }
        };
        self.db.conn.execute(
            "INSERT INTO book_authors (book_id, author_id, role, position) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT (book_id, author_id, role) DO UPDATE SET position = ?4",
            params![book_id, author_id, role, position],
        )?;
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Identifiers
    // -----------------------------------------------------------------------

    pub(super) fn merge_book_identifier(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let book_id = op.entity_id.to_string();
        let Some(obj) = Self::fields(op) else {
            return Ok(rejected("identifier op missing fields"));
        };
        let (Some(scheme), Some(value)) = (text(obj, "scheme"), text(obj, "value")) else {
            return Ok(rejected("identifier op missing scheme or value"));
        };
        let valid = match scheme {
            "isbn" => Isbn::parse(value).is_ok_and(|i| i.as_str() == value),
            "goodreads" => !value.trim().is_empty() && value.trim() == value,
            _ => false,
        };
        if !valid {
            return Ok(rejected("invalid identifier"));
        }
        if !self.exists("book", &book_id)? {
            return Ok(Self::deferred("book", &book_id));
        }
        let key = identifier_key(scheme, value);
        if !sync_state::advance_link(
            self.db,
            IDENTIFIER,
            &book_id,
            &key,
            &Version::of(op),
            &op.device_id,
            op.op_type != OpType::Delete,
            None,
        )? {
            return Ok(MergeOutcome::Skipped {
                reason: "a newer write holds this identifier",
            });
        }
        self.show_identifier(&key)?;
        if scheme == "isbn" {
            self.upsert_provenance(&book_id, "isbns", &op.hlc.to_canonical())?;
        }
        Ok(MergeOutcome::Applied)
    }

    /// Re-derive the owners of every identifier `book_id` links (its deletion changed which
    /// book is preferred).
    pub(super) fn reshow_identifiers_of(&self, book_id: &str) -> Result<(), DbError> {
        for link in sync_state::links_of(self.db, IDENTIFIER, book_id)? {
            self.show_identifier(&link.key)?;
        }
        Ok(())
    }

    /// The book an identifier belongs to: among existing books with a present link, a live one
    /// before a deleted one, then the newest link.
    fn identifier_owner(&self, key: &str) -> Result<Option<String>, DbError> {
        let mut best: Option<(bool, Link)> = None;
        for link in sync_state::links_with_key(self.db, IDENTIFIER, key)? {
            if !link.present {
                continue;
            }
            let deleted: Option<Option<String>> = self
                .db
                .conn
                .query_row(
                    "SELECT deleted_at FROM books WHERE id = ?1",
                    [&link.parent_id],
                    |r| r.get(0),
                )
                .optional()?;
            let Some(deleted) = deleted else { continue };
            let live = deleted.is_none();
            let better = match &best {
                None => true,
                Some((best_live, best_link)) => {
                    (live, &link.version) > (*best_live, &best_link.version)
                }
            };
            if better {
                best = Some((live, link));
            }
        }
        Ok(best.map(|(_, link)| link.parent_id))
    }

    fn show_identifier(&self, key: &str) -> Result<(), DbError> {
        let Some((scheme, value)) = key.split_once(':') else {
            return Ok(());
        };
        match scheme {
            "isbn" => {
                match self.identifier_owner(key)? {
                    Some(owner) => self.db.conn.execute(
                        "INSERT INTO isbns (isbn, book_id) VALUES (?1, ?2)
                         ON CONFLICT (isbn) DO UPDATE SET book_id = ?2",
                        params![value, owner],
                    )?,
                    None => self
                        .db
                        .conn
                        .execute("DELETE FROM isbns WHERE isbn = ?1", [value])?,
                };
            }
            "goodreads" => {
                // A book shows the newest Goodreads id it owns. Clear every book linking this id
                // first so the unique index never sees two holders.
                let books: Vec<String> = sync_state::links_with_key(self.db, IDENTIFIER, key)?
                    .into_iter()
                    .map(|l| l.parent_id)
                    .collect();
                let mut shown = Vec::new();
                for book in &books {
                    shown.push((book, self.goodreads_id_of(book)?));
                }
                for book in &books {
                    self.db
                        .conn
                        .execute("UPDATE books SET goodreads_id = NULL WHERE id = ?1", [book])?;
                }
                for (book, id) in shown {
                    if let Some(id) = id {
                        self.db.conn.execute(
                            "UPDATE books SET goodreads_id = NULL WHERE goodreads_id = ?1",
                            [&id],
                        )?;
                        self.db.conn.execute(
                            "UPDATE books SET goodreads_id = ?1 WHERE id = ?2",
                            params![id, book],
                        )?;
                    }
                }
            }
            _ => {}
        }
        Ok(())
    }

    /// The Goodreads id `book_id` shows: its newest present Goodreads link that it owns.
    fn goodreads_id_of(&self, book_id: &str) -> Result<Option<String>, DbError> {
        let mut links: Vec<Link> = sync_state::links_of(self.db, IDENTIFIER, book_id)?
            .into_iter()
            .filter(|l| l.present && l.key.starts_with("goodreads:"))
            .collect();
        links.sort_by(|a, b| b.version.cmp(&a.version));
        for link in links {
            if self.identifier_owner(&link.key)?.as_deref() == Some(book_id) {
                return Ok(link.key.split_once(':').map(|(_, v)| v.to_string()));
            }
        }
        Ok(None)
    }

    // -----------------------------------------------------------------------
    // Shelves and memberships
    // -----------------------------------------------------------------------

    pub(super) fn merge_shelf(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let Some(obj) = Self::fields(op) else {
            return Ok(rejected("shelf op missing fields"));
        };
        let Some(name) = text(obj, "name").filter(|n| !n.trim().is_empty()) else {
            return Ok(rejected("shelf op missing name"));
        };
        let version = Version::of(op);
        let present = op.op_type != OpType::Delete;
        if op.op_type == OpType::Create {
            self.note_shelf_created(name, op)?;
        }
        if !present {
            sync_state::record_tombstone(self.db, SHELF, name, &version, &op.device_id)?;
        }
        let value = serde_json::json!({
            "is_smart": obj.get("is_smart").and_then(|v| v.as_bool()).unwrap_or(false),
            "smart_filter": text(obj, "smart_filter"),
        })
        .to_string();
        let won = sync_state::advance_link(
            self.db,
            SHELF,
            name,
            "",
            &version,
            &op.device_id,
            present,
            Some(&value),
        )?;
        self.show_shelf(name)?;
        Ok(if won {
            MergeOutcome::Applied
        } else {
            MergeOutcome::Skipped {
                reason: "a newer write holds this shelf",
            }
        })
    }

    /// A shelf dates from its earliest create.
    fn note_shelf_created(&self, name: &str, op: &SyncOp) -> Result<(), DbError> {
        let earliest = sync_state::link(self.db, SHELF_CREATED, name, "")?
            .and_then(|l| l.value)
            .and_then(|v| chrono::DateTime::parse_from_rfc3339(&v).ok());
        if earliest.is_some_and(|e| e <= op.hlc.physical) {
            return Ok(());
        }
        self.db.conn.execute(
            "INSERT INTO sync_links (kind, parent_id, link_key, version, device_id, present, value)
             VALUES (?1, ?2, '', ?3, ?4, 1, ?5)
             ON CONFLICT (kind, parent_id, link_key) DO UPDATE SET value = ?5",
            params![
                SHELF_CREATED,
                name,
                Version::of(op).encode(),
                op.device_id.to_string(),
                op.hlc.physical.to_rfc3339()
            ],
        )?;
        Ok(())
    }

    fn show_shelf(&self, name: &str) -> Result<(), DbError> {
        match sync_state::link(self.db, SHELF, name, "")? {
            Some(link) if link.present => {
                let value: serde_json::Value = link
                    .value
                    .as_deref()
                    .and_then(|v| serde_json::from_str(v).ok())
                    .unwrap_or_default();
                let is_smart = value
                    .get("is_smart")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                let filter = value.get("smart_filter").and_then(|v| v.as_str());
                let created = sync_state::link(self.db, SHELF_CREATED, name, "")?
                    .and_then(|l| l.value)
                    .unwrap_or_else(|| link.version.hlc.physical.to_rfc3339());
                self.db.conn.execute(
                    "INSERT INTO shelves (id, name, is_smart, smart_filter, created_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT (name) DO UPDATE SET is_smart = ?3, smart_filter = ?4,
                         created_at = ?5",
                    params![Uuid::now_v7().to_string(), name, is_smart, filter, created],
                )?;
            }
            Some(_) => {
                self.db
                    .conn
                    .execute("DELETE FROM shelves WHERE name = ?1", [name])?;
            }
            None => {}
        }
        for link in sync_state::links_with_key(self.db, MEMBERSHIP, name)? {
            self.show_membership(&link.parent_id, name)?;
        }
        Ok(())
    }

    pub(super) fn merge_shelf_book(&self, op: &SyncOp) -> Result<MergeOutcome, DbError> {
        let book_id = op.entity_id.to_string();
        let Some(name) = Self::fields(op)
            .and_then(|o| text(o, "shelf_name"))
            .filter(|n| !n.trim().is_empty())
        else {
            return Ok(rejected("shelf membership op missing shelf_name"));
        };
        if !self.exists("book", &book_id)? {
            return Ok(Self::deferred("book", &book_id));
        }
        if !sync_state::advance_link(
            self.db,
            MEMBERSHIP,
            &book_id,
            name,
            &Version::of(op),
            &op.device_id,
            op.op_type != OpType::Delete,
            None,
        )? {
            return Ok(MergeOutcome::Skipped {
                reason: "a newer write holds this membership",
            });
        }
        self.show_membership(&book_id, name)?;
        Ok(MergeOutcome::Applied)
    }

    fn show_membership(&self, book_id: &str, name: &str) -> Result<(), DbError> {
        let shelf: Option<(String, bool)> = self
            .db
            .conn
            .query_row(
                "SELECT id, is_smart FROM shelves WHERE name = ?1",
                [name],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((shelf_id, is_smart)) = shelf else {
            return Ok(());
        };
        let link = sync_state::link(self.db, MEMBERSHIP, book_id, name)?;
        let deleted_since = sync_state::tombstone(self.db, SHELF, name)?;
        let visible = !is_smart
            && self.exists("book", book_id)?
            && link.is_some_and(|l| {
                l.present && deleted_since.as_ref().is_none_or(|(d, _)| l.version > *d)
            });
        if visible {
            self.db.conn.execute(
                "INSERT OR IGNORE INTO book_shelves (book_id, shelf_id) VALUES (?1, ?2)",
                params![book_id, shelf_id],
            )?;
        } else {
            self.db.conn.execute(
                "DELETE FROM book_shelves WHERE book_id = ?1 AND shelf_id = ?2",
                params![book_id, shelf_id],
            )?;
        }
        Ok(())
    }
}
