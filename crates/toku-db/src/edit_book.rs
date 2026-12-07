//! Editing a book (R-09): its metadata, author list, general tags, and shelves.
//!
//! Every edit is one atomic write. Each field the edit changes is recorded as the user's
//! (`user` provenance with the override flag), which importers and lookups never overwrite:
//! they skip books already in the library. With sync set up, the edit emits a Book Update with
//! the changed fields, author link Create/Delete ops, and tag and shelf membership ops.

use chrono::Utc;
use serde::{Deserialize, Deserializer, Serialize};
use toku_core::{Author, BookFormat, ContributorRole, EntityType, OpType, Shelf, TagType};
use uuid::Uuid;

use crate::add_book::{clean, upsert_provenance};
use crate::reading::SavepointGuard;
use crate::{BookRepository, Database, DbError, SyncRepository};

/// A field present in the edit (`Some`), possibly as `null` to clear it (`Some(None)`).
fn present<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(d).map(Some)
}

/// Changes to a book's metadata. A missing field is left as it is; for optional fields, `null`
/// (or an empty string) clears it.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BookEdit {
    pub title: Option<String>,
    #[serde(deserialize_with = "present")]
    pub subtitle: Option<Option<String>>,
    /// The full author list in order, replacing the current one.
    pub authors: Option<Vec<ContributorEdit>>,
    #[serde(deserialize_with = "present")]
    pub page_count: Option<Option<i32>>,
    #[serde(deserialize_with = "present")]
    pub duration_minutes: Option<Option<i32>>,
    /// `physical`, `ebook`, or `audiobook`.
    pub format: Option<String>,
    #[serde(deserialize_with = "present")]
    pub pub_date: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    pub language: Option<Option<String>>,
    #[serde(deserialize_with = "present")]
    pub description: Option<Option<String>>,
}

/// One entry of a book's author list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContributorEdit {
    pub name: String,
    /// `author` (default), `editor`, `translator`, `illustrator`, or `narrator`.
    #[serde(default)]
    pub role: Option<String>,
}

fn invalid(message: impl Into<String>) -> DbError {
    DbError::InvalidInput(message.into())
}

/// A trimmed optional text field: `None` when cleared or blank.
fn text(value: &Option<String>) -> Option<String> {
    clean(value)
}

fn positive(value: Option<i32>, message: &str) -> Result<Option<i32>, DbError> {
    match value {
        Some(n) if n <= 0 => Err(invalid(message)),
        other => Ok(other),
    }
}

/// A save from the edit screen: the metadata fields the user changed, the values they saw for
/// those fields, and the tags and shelves they added or removed.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct BookEditRequest {
    pub edit: BookEdit,
    /// The stored values the user saw for exactly the fields `edit` changes (the author list as
    /// a whole). If any is no longer the book's value, the save fails with
    /// [`DbError::Conflict`] and nothing is written.
    pub expected: BookEdit,
    /// General tags to add and remove (by name; ASCII letter case ignored).
    pub add_tags: Vec<String>,
    pub remove_tags: Vec<String>,
    /// Existing shelves the user chose (exact names). One that no longer exists (deleted on
    /// another device) fails the save with [`DbError::Conflict`] rather than being recreated.
    pub join_shelves: Vec<String>,
    /// Shelf names the user typed: an existing shelf by that name, or a new shelf.
    pub new_shelves: Vec<String>,
    /// Shelves to take the book off (exact names).
    pub remove_shelves: Vec<String>,
}

/// What a save changed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct EditOutcome {
    /// Metadata fields that changed (`authors` for the author list).
    pub changed: Vec<String>,
    pub tags_changed: bool,
    pub shelves_changed: bool,
}

/// Save an edit, its tags, and its shelves in one transaction: all of it, or (on any error,
/// including a [`DbError::Conflict`] when the book changed since the user saw it) none of it.
/// Tags and shelves are applied as additions and removals to the book's current ones, so a tag
/// or shelf another device added meanwhile is kept.
pub fn edit_book(
    db: &Database,
    book_id: &Uuid,
    request: &BookEditRequest,
) -> Result<EditOutcome, DbError> {
    let guard = SavepointGuard::begin(&db.conn)?;
    let repo = BookRepository::new(db);
    let book = live_book(&repo, book_id)?;
    check_expected(db, &book, &request.edit, &request.expected)?;
    let changed = update_book_metadata(db, book_id, &request.edit)?;
    let tags_changed = change_book_tags(db, book_id, &request.add_tags, &request.remove_tags)?;
    let shelves_changed = change_book_shelves(
        db,
        book_id,
        &request.join_shelves,
        &request.new_shelves,
        &request.remove_shelves,
    )?;
    guard.release()?;
    Ok(EditOutcome {
        changed,
        tags_changed,
        shelves_changed,
    })
}

/// Fail unless `expected` names every field `edit` changes and each still matches the stored
/// value exactly (as the user saw it, not normalized).
fn check_expected(
    db: &Database,
    book: &toku_core::Book,
    edit: &BookEdit,
    expected: &BookEdit,
) -> Result<(), DbError> {
    let missing = (edit.title.is_some() && expected.title.is_none())
        || (edit.subtitle.is_some() && expected.subtitle.is_none())
        || (edit.authors.is_some() && expected.authors.is_none())
        || (edit.page_count.is_some() && expected.page_count.is_none())
        || (edit.duration_minutes.is_some() && expected.duration_minutes.is_none())
        || (edit.format.is_some() && expected.format.is_none())
        || (edit.pub_date.is_some() && expected.pub_date.is_none())
        || (edit.language.is_some() && expected.language.is_none())
        || (edit.description.is_some() && expected.description.is_none());
    if missing {
        return Err(invalid(
            "Each changed field needs the value it had when editing began.",
        ));
    }
    let mut same = expected.title.as_ref().is_none_or(|t| *t == book.title);
    same &= expected
        .subtitle
        .as_ref()
        .is_none_or(|v| *v == book.subtitle);
    same &= expected
        .pub_date
        .as_ref()
        .is_none_or(|v| *v == book.pub_date);
    same &= expected
        .language
        .as_ref()
        .is_none_or(|v| *v == book.language);
    same &= expected
        .description
        .as_ref()
        .is_none_or(|v| *v == book.description);
    same &= expected.page_count.is_none_or(|v| v == book.page_count);
    same &= expected
        .duration_minutes
        .is_none_or(|v| v == book.duration_minutes);
    same &= expected
        .format
        .as_ref()
        .is_none_or(|f| f.as_str() == book.format.as_str());
    if let Some(authors) = &expected.authors {
        let seen: Vec<(String, String)> = authors
            .iter()
            .map(|a| {
                (
                    a.name.clone(),
                    a.role.clone().unwrap_or_else(|| "author".into()),
                )
            })
            .collect();
        let current = stored_contributors(db, &book.id)?;
        same &= seen == current;
    }
    if same {
        Ok(())
    } else {
        Err(DbError::Conflict(format!(
            "\"{}\" changed on another device while you were editing.",
            book.title
        )))
    }
}

/// Apply `edit` to the book. Returns the names of the fields that changed (`authors` for the
/// author list), empty when the edit matched the book as it is.
pub fn update_book_metadata(
    db: &Database,
    book_id: &Uuid,
    edit: &BookEdit,
) -> Result<Vec<String>, DbError> {
    let repo = BookRepository::new(db);
    let book = live_book(&repo, book_id)?;

    // Validate everything before writing anything.
    let mut fields: Vec<(&'static str, serde_json::Value)> = Vec::new();
    if let Some(title) = &edit.title {
        let title = title.trim();
        if title.is_empty() {
            return Err(invalid("A book needs a title."));
        }
        if title != book.title {
            fields.push(("title", title.into()));
        }
    }
    let mut text_field =
        |name: &'static str, new: &Option<Option<String>>, old: &Option<String>| {
            if let Some(new) = new {
                let new = text(new);
                if new != *old {
                    fields.push((name, new.into()));
                }
            }
        };
    text_field("subtitle", &edit.subtitle, &book.subtitle);
    text_field("pub_date", &edit.pub_date, &book.pub_date);
    text_field("language", &edit.language, &book.language);
    text_field("description", &edit.description, &book.description);
    if let Some(pages) = edit.page_count {
        let pages = positive(pages, "The page count must be more than 0.")?;
        if pages != book.page_count {
            fields.push(("page_count", pages.into()));
        }
    }
    if let Some(minutes) = edit.duration_minutes {
        let minutes = positive(minutes, "The length must be more than 0 minutes.")?;
        if minutes != book.duration_minutes {
            fields.push(("duration_minutes", minutes.into()));
        }
    }
    if let Some(format) = &edit.format {
        let format = format
            .trim()
            .parse::<BookFormat>()
            .map_err(|_| invalid(format!("\"{}\" isn't a book format.", format.trim())))?;
        if format != book.format {
            fields.push(("format", format.as_str().into()));
        }
    }
    let authors = edit.authors.as_deref().map(contributors).transpose()?;

    let guard = SavepointGuard::begin(&db.conn)?;
    let now = Utc::now().to_rfc3339();
    let mut changed: Vec<String> = Vec::new();
    for (field, value) in &fields {
        // `field` comes from the fixed list above.
        db.conn.execute(
            &format!("UPDATE books SET {field} = ?1, updated_at = ?2 WHERE id = ?3"),
            rusqlite::params![json_to_sql(value), now, book_id.to_string()],
        )?;
        upsert_provenance(db, book_id, field, "user", &now, true)?;
        changed.push(field.to_string());
    }
    if !fields.is_empty() {
        let update: serde_json::Map<String, serde_json::Value> = fields
            .iter()
            .map(|(k, v)| (k.to_string(), v.clone()))
            .collect();
        SyncRepository::new(db).emit_local_op(
            EntityType::Book,
            *book_id,
            OpType::Update,
            Some(serde_json::Value::Object(update)),
        )?;
    }
    if let Some(authors) = authors
        && replace_authors(db, &repo, book_id, &authors)?
    {
        upsert_provenance(db, book_id, "authors", "user", &now, true)?;
        db.conn.execute(
            "UPDATE books SET updated_at = ?1 WHERE id = ?2",
            rusqlite::params![now, book_id.to_string()],
        )?;
        changed.push("authors".to_string());
    }
    if !changed.is_empty() {
        repo.update_search_text(book_id)?;
    }
    guard.release()?;
    Ok(changed)
}

fn json_to_sql(value: &serde_json::Value) -> rusqlite::types::Value {
    match value {
        serde_json::Value::Null => rusqlite::types::Value::Null,
        serde_json::Value::Number(n) => n.as_i64().map_or(
            rusqlite::types::Value::Null,
            rusqlite::types::Value::Integer,
        ),
        serde_json::Value::String(s) => rusqlite::types::Value::Text(s.clone()),
        other => rusqlite::types::Value::Text(other.to_string()),
    }
}

fn live_book(repo: &BookRepository, book_id: &Uuid) -> Result<toku_core::Book, DbError> {
    repo.get_book(book_id).map_err(|e| match e {
        DbError::NotFound(_) | DbError::Sqlite(rusqlite::Error::QueryReturnedNoRows) => {
            DbError::NotFound("This book isn't in your library.".to_string())
        }
        e => e,
    })
}

/// The book's contributors as stored (name and role, unparsed) in their one order: authors
/// first, then by position and name (as the book's details list them).
fn stored_contributors(db: &Database, book_id: &Uuid) -> Result<Vec<(String, String)>, DbError> {
    let mut stmt = db.conn.prepare(
        "SELECT a.name, ba.role FROM book_authors ba JOIN authors a ON a.id = ba.author_id
         WHERE ba.book_id = ?1
         ORDER BY ba.role <> 'author', ba.position, a.name, a.id",
    )?;
    let rows = stmt.query_map([book_id.to_string()], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// [`stored_contributors`] with parsed roles.
#[cfg(test)]
fn current_contributors(
    db: &Database,
    book_id: &Uuid,
) -> Result<Vec<(String, ContributorRole)>, DbError> {
    stored_contributors(db, book_id)?
        .into_iter()
        .map(|(name, role)| {
            let role = role
                .parse::<ContributorRole>()
                .map_err(|e| DbError::InvalidOperation(e.to_string()))?;
            Ok((name, role))
        })
        .collect()
}

/// The cleaned author list: trimmed, blank names dropped, each name and role once, authors
/// before other roles (otherwise in the given order).
fn contributors(list: &[ContributorEdit]) -> Result<Vec<(String, ContributorRole)>, DbError> {
    let mut out: Vec<(String, ContributorRole)> = Vec::new();
    for entry in list {
        let name = entry.name.trim();
        if name.is_empty() {
            continue;
        }
        let role = match entry.role.as_deref().map(str::trim) {
            None | Some("") => ContributorRole::Author,
            Some(role) => role
                .parse::<ContributorRole>()
                .map_err(|_| invalid(format!("\"{role}\" isn't a contributor role.")))?,
        };
        if !out.iter().any(|(n, r)| n == name && *r == role) {
            out.push((name.to_string(), role));
        }
    }
    out.sort_by_key(|(_, role)| *role != ContributorRole::Author);
    Ok(out)
}

/// Make the book's author list `authors`, in order. Returns whether it changed.
fn replace_authors(
    db: &Database,
    repo: &BookRepository,
    book_id: &Uuid,
    authors: &[(String, ContributorRole)],
) -> Result<bool, DbError> {
    let stored = stored_contributors(db, book_id)?;
    let canonical: Vec<(String, String)> = authors
        .iter()
        .map(|(name, role)| (name.clone(), role.as_str().to_string()))
        .collect();
    if stored == canonical {
        return Ok(false);
    }
    // Links are identified by their stored role; one not in the list, or stored in another
    // form than its role's (for example "Author" from another device), is removed and, if
    // still wanted, added back below.
    for (name, role) in &stored {
        if !canonical.contains(&(name.clone(), role.clone())) {
            repo.remove_book_author(book_id, name, role)?;
        }
    }
    for (position, (name, role)) in authors.iter().enumerate() {
        repo.add_book_author(&Author::new(name.as_str()), book_id, *role, position as i32)?;
    }
    Ok(true)
}

/// Trimmed, non-blank names, each once (ASCII letter case ignored, as tags match).
fn distinct_names(list: &[String]) -> Vec<&str> {
    let mut out: Vec<&str> = Vec::new();
    for name in list.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        if !out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            out.push(name);
        }
    }
    out
}

/// Make the book's general tags exactly `names` (case-insensitive, like tags themselves: a name
/// differing only in case keeps the existing tag). Mood, pace, and content-warning tags are
/// left alone. Returns whether anything changed.
pub fn set_book_tags(db: &Database, book_id: &Uuid, names: &[String]) -> Result<bool, DbError> {
    let repo = BookRepository::new(db);
    let guard = SavepointGuard::begin(&db.conn)?;
    live_book(&repo, book_id)?;
    let wanted = distinct_names(names);
    let remove: Vec<String> = repo
        .get_book_tags_by_type(book_id, TagType::General)?
        .into_iter()
        .filter(|t| !wanted.iter().any(|w| w.eq_ignore_ascii_case(&t.name)))
        .map(|t| t.name)
        .collect();
    let add: Vec<String> = wanted.iter().map(|w| w.to_string()).collect();
    let changed = change_book_tags(db, book_id, &add, &remove)?;
    guard.release()?;
    Ok(changed)
}

/// Add general tags (typed names: trimmed, ASCII letter case ignored) and remove others (their
/// stored names, untrimmed, ASCII letter case ignored, as tag names are unique). Adding a tag
/// the book has, or removing one it doesn't, does nothing. Returns whether anything changed.
pub fn change_book_tags(
    db: &Database,
    book_id: &Uuid,
    add: &[String],
    remove: &[String],
) -> Result<bool, DbError> {
    let repo = BookRepository::new(db);
    let guard = SavepointGuard::begin(&db.conn)?;
    live_book(&repo, book_id)?;
    let general = |repo: &BookRepository| repo.get_book_tags_by_type(book_id, TagType::General);
    let mut changed = false;
    for name in remove {
        if let Some(tag) = general(&repo)?
            .into_iter()
            .find(|t| t.name.eq_ignore_ascii_case(name))
        {
            repo.remove_tag_from_book(book_id, &tag.name)?;
            changed = true;
        }
    }
    for name in distinct_names(add) {
        if !general(&repo)?
            .iter()
            .any(|t| t.name.eq_ignore_ascii_case(name))
        {
            repo.add_tag_to_book(book_id, name)?;
            changed = true;
        }
    }
    guard.release()?;
    Ok(changed)
}

/// Make the book's (regular) shelves exactly `names` (each resolved as in
/// [`change_book_shelves`]). Returns whether anything changed.
pub fn set_book_shelves(db: &Database, book_id: &Uuid, names: &[String]) -> Result<bool, DbError> {
    let repo = BookRepository::new(db);
    let guard = SavepointGuard::begin(&db.conn)?;
    live_book(&repo, book_id)?;
    let mut shelves = shelf_catalog(&repo)?;
    let mut wanted: Vec<String> = Vec::new();
    for name in names.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        let name = resolve_shelf(&mut shelves, name)?;
        if !wanted.contains(&name) {
            wanted.push(name);
        }
    }
    let remove: Vec<String> = repo
        .get_book_shelves(book_id)?
        .into_iter()
        .filter(|s| !s.is_smart && !wanted.contains(&s.name))
        .map(|s| s.name)
        .collect();
    let changed = change_book_shelves(db, book_id, &[], &wanted, &remove)?;
    guard.release()?;
    Ok(changed)
}

/// The shelf a typed name means: the shelf with exactly that name, else the one shelf whose
/// name differs only in ASCII letter case, else a new shelf with that name. Refused for a smart
/// shelf (books join it by its rules) and when several shelves differ only in letter case.
fn resolve_shelf(shelves: &mut Vec<(String, bool)>, name: &str) -> Result<String, DbError> {
    let shelf = match shelves.iter().find(|s| s.0 == name) {
        Some(exact) => Some(exact),
        None => {
            let folded: Vec<&(String, bool)> = shelves
                .iter()
                .filter(|s| s.0.eq_ignore_ascii_case(name))
                .collect();
            if folded.len() > 1 {
                return Err(invalid(format!(
                    "Several shelves are named \"{name}\" in different letter case; choose one \
                     from the list."
                )));
            }
            folded.first().copied()
        }
    };
    match shelf {
        Some((name, true)) => Err(invalid(format!(
            "\"{name}\" is a smart shelf: books join it by its rules."
        ))),
        Some((name, false)) => Ok(name.clone()),
        None => {
            // A later name in the same save resolves to this one.
            shelves.push((name.to_string(), false));
            Ok(name.to_string())
        }
    }
}

/// Every shelf's name and whether it's smart.
fn shelf_catalog(repo: &BookRepository) -> Result<Vec<(String, bool)>, DbError> {
    Ok(repo
        .list_shelves()?
        .into_iter()
        .map(|s| (s.name, s.is_smart))
        .collect())
}

/// Put the book on shelves and take it off others. `join` names existing shelves exactly: one
/// that no longer exists (deleted on another device) or became smart fails with
/// [`DbError::Conflict`]. `create` names are typed by the user and resolved as in
/// [`resolve_shelf`] (a new name makes a shelf). `remove` names are exact. Already on, or
/// already off, does nothing. Returns whether anything changed.
pub fn change_book_shelves(
    db: &Database,
    book_id: &Uuid,
    join: &[String],
    create: &[String],
    remove: &[String],
) -> Result<bool, DbError> {
    let repo = BookRepository::new(db);
    let guard = SavepointGuard::begin(&db.conn)?;
    live_book(&repo, book_id)?;
    let mut shelves = shelf_catalog(&repo)?;
    let mut targets: Vec<String> = Vec::new();
    for name in join {
        match shelves.iter().find(|s| &s.0 == name) {
            Some((name, false)) => targets.push(name.clone()),
            _ => {
                return Err(DbError::Conflict(format!(
                    "The shelf \"{name}\" was changed or deleted on another device."
                )));
            }
        }
    }
    for name in create.iter().map(|n| n.trim()).filter(|n| !n.is_empty()) {
        let name = resolve_shelf(&mut shelves, name)?;
        if !targets.contains(&name) {
            targets.push(name);
        }
    }
    let on = |repo: &BookRepository| -> Result<Vec<String>, DbError> {
        Ok(repo
            .get_book_shelves(book_id)?
            .into_iter()
            .filter(|s| !s.is_smart)
            .map(|s| s.name)
            .collect())
    };
    let mut changed = false;
    for name in remove {
        if on(&repo)?.contains(name) {
            repo.remove_book_from_shelf(book_id, name)?;
            changed = true;
        }
    }
    for name in &targets {
        if !on(&repo)?.contains(name) {
            repo.add_book_to_shelf(book_id, name)?;
            changed = true;
        }
    }
    guard.release()?;
    Ok(changed)
}

/// Make an empty regular shelf. The name is trimmed and must not match an existing shelf, in
/// any letter case.
pub fn create_shelf(db: &Database, name: &str) -> Result<Shelf, DbError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid("A shelf needs a name."));
    }
    let repo = BookRepository::new(db);
    if let Some(existing) = repo
        .list_shelves()?
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
    {
        return Err(invalid(format!(
            "You already have a shelf named \"{}\".",
            existing.name
        )));
    }
    repo.create_shelf(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewBook, add_book_full};

    fn db() -> Database {
        Database::open_in_memory().unwrap()
    }

    fn dune(db: &Database) -> Uuid {
        add_book_full(
            db,
            &NewBook {
                title: "Dune".to_string(),
                authors: vec!["Frank Herbert".to_string()],
                page_count: Some(412),
                language: Some("en".to_string()),
                ..Default::default()
            },
        )
        .unwrap()
        .book_id
    }

    fn edit(json: serde_json::Value) -> BookEdit {
        serde_json::from_value(json).unwrap()
    }

    fn provenance(db: &Database, id: &Uuid, field: &str) -> Option<(String, bool)> {
        db.conn
            .query_row(
                "SELECT source, is_user_override FROM metadata_provenance
                 WHERE book_id = ?1 AND field_name = ?2",
                [id.to_string(), field.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok()
    }

    #[test]
    fn changed_fields_are_saved_as_the_users_and_others_are_left_alone() {
        let db = db();
        let id = dune(&db);
        let changed = update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({
                "title": "  Dune (Deluxe)  ",
                "subtitle": "Book One",
                "page_count": 412,
                "language": null,
                "format": "ebook",
                "authors": [
                    {"name": "Frank Herbert"},
                    {"name": "Brian Herbert", "role": "editor"},
                ],
            })),
        )
        .unwrap();
        assert_eq!(
            changed,
            ["title", "subtitle", "language", "format", "authors"],
            "the unchanged page count isn't listed"
        );
        let repo = BookRepository::new(&db);
        let book = repo.get_book(&id).unwrap();
        assert_eq!(book.title, "Dune (Deluxe)");
        assert_eq!(book.subtitle.as_deref(), Some("Book One"));
        assert_eq!(book.language, None);
        assert_eq!(book.format, BookFormat::Ebook);
        let authors: Vec<(String, ContributorRole)> = repo
            .get_book_authors(&id)
            .unwrap()
            .into_iter()
            .map(|(a, l)| (a.name, l.role))
            .collect();
        assert_eq!(
            authors,
            [
                ("Frank Herbert".to_string(), ContributorRole::Author),
                ("Brian Herbert".to_string(), ContributorRole::Editor)
            ]
        );
        for field in ["title", "subtitle", "language", "format", "authors"] {
            assert_eq!(
                provenance(&db, &id, field),
                Some(("user".to_string(), true)),
                "{field}"
            );
        }
        assert_eq!(
            provenance(&db, &id, "page_count"),
            Some(("user".to_string(), false))
        );
        let search: String = db
            .conn
            .query_row("SELECT search_text FROM books", [], |r| r.get(0))
            .unwrap();
        assert!(
            search.contains("Deluxe") && search.contains("Brian Herbert"),
            "{search}"
        );

        // The same edit again changes nothing.
        let again = update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({"title": "Dune (Deluxe)", "language": ""})),
        )
        .unwrap();
        assert!(again.is_empty());
    }

    #[test]
    fn removing_an_author_and_reordering_the_rest() {
        let db = db();
        let id = dune(&db);
        update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({"authors": [{"name": "A"}, {"name": "B"}, {"name": "C"}]})),
        )
        .unwrap();
        update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({"authors": [{"name": "C"}, {"name": "A"}, {"name": " "}]})),
        )
        .unwrap();
        let names: Vec<String> = BookRepository::new(&db)
            .get_book_authors(&id)
            .unwrap()
            .into_iter()
            .map(|(a, _)| a.name)
            .collect();
        assert_eq!(names, ["C", "A"]);
    }

    #[test]
    fn bad_edits_write_nothing() {
        let db = db();
        let id = dune(&db);
        for bad in [
            serde_json::json!({"title": " "}),
            serde_json::json!({"page_count": 0}),
            serde_json::json!({"duration_minutes": -5}),
            serde_json::json!({"format": "scroll"}),
            serde_json::json!({"subtitle": "Ok", "authors": [{"name": "X", "role": "muse"}]}),
        ] {
            let err = update_book_metadata(&db, &id, &edit(bad.clone())).unwrap_err();
            assert!(matches!(err, DbError::InvalidInput(_)), "{bad}: {err}");
        }
        assert!(serde_json::from_value::<BookEdit>(serde_json::json!({"rating": 5})).is_err());
        let book = BookRepository::new(&db).get_book(&id).unwrap();
        assert_eq!(book.subtitle, None);
        assert_eq!(provenance(&db, &id, "subtitle"), None);

        BookRepository::new(&db).delete_book(&id).unwrap();
        let gone = update_book_metadata(&db, &id, &edit(serde_json::json!({"title": "X"})));
        assert!(matches!(gone, Err(DbError::NotFound(_))));
    }

    #[test]
    fn tags_are_set_ignoring_case_and_typed_tags_stay() {
        let db = db();
        let id = dune(&db);
        let repo = BookRepository::new(&db);
        repo.add_tag_to_book(&id, "SciFi").unwrap();
        repo.add_tag_to_book(&id, "desert").unwrap();
        repo.add_typed_tag_to_book(&id, "dark", TagType::Mood)
            .unwrap();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(set_book_tags(&db, &id, &names(&["scifi", "classic", " ", "Classic"])).unwrap());
        let mut tags: Vec<(String, TagType)> = repo
            .get_book_tags(&id)
            .unwrap()
            .into_iter()
            .map(|t| (t.name, t.tag_type))
            .collect();
        tags.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            tags,
            [
                ("SciFi".to_string(), TagType::General),
                ("classic".to_string(), TagType::General),
                ("dark".to_string(), TagType::Mood),
            ]
        );
        assert!(!set_book_tags(&db, &id, &names(&["CLASSIC", "scifi"])).unwrap());
    }

    #[test]
    fn shelves_are_set_and_smart_shelves_refused() {
        let db = db();
        let id = dune(&db);
        create_shelf(&db, "Favorites").unwrap();
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(set_book_shelves(&db, &id, &names(&["favorites", "Later"])).unwrap());
        let shelves: Vec<String> = BookRepository::new(&db)
            .get_book_shelves(&id)
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect();
        assert_eq!(shelves, ["Favorites", "Later"]);
        assert!(set_book_shelves(&db, &id, &names(&["Later"])).unwrap());
        assert_eq!(
            BookRepository::new(&db)
                .get_book_shelves(&id)
                .unwrap()
                .len(),
            1
        );

        BookRepository::new(&db)
            .create_smart_shelf(
                "Long",
                &toku_core::SmartFilter::parse("pages:>400").unwrap(),
            )
            .unwrap();
        let err = set_book_shelves(&db, &id, &names(&["long"])).unwrap_err();
        assert!(matches!(err, DbError::InvalidInput(_)));
        assert!(matches!(
            create_shelf(&db, "FAVORITES"),
            Err(DbError::InvalidInput(_))
        ));
        assert!(matches!(
            create_shelf(&db, "  "),
            Err(DbError::InvalidInput(_))
        ));
        assert_eq!(create_shelf(&db, " Next ").unwrap().name, "Next");
    }

    #[test]
    fn edits_emit_sync_ops_for_the_book_its_authors_tags_and_shelves() {
        let db = db();
        let sync = SyncRepository::new(&db);
        sync.get_or_create_device("test").unwrap();
        let id = dune(&db);
        let before = sync.count_unpushed_ops().unwrap() as usize;
        update_book_metadata(
            &db,
            &id,
            &edit(serde_json::json!({
                "title": "Dune (Deluxe)",
                "authors": [{"name": "Brian Herbert"}],
            })),
        )
        .unwrap();
        set_book_tags(&db, &id, &["classic".to_string()]).unwrap();
        set_book_shelves(&db, &id, &["Favorites".to_string()]).unwrap();
        let ops: Vec<(String, OpType)> = sync
            .get_unpushed_ops()
            .unwrap()
            .into_iter()
            .skip(before)
            .map(|o| (o.entity_type.as_str().to_string(), o.op_type))
            .collect();
        let has = |kind: &str, op: OpType| ops.iter().any(|(k, o)| k == kind && *o == op);
        assert!(has("book", OpType::Update));
        assert!(has("book_author", OpType::Delete), "Frank Herbert removed");
        assert!(has("book_author", OpType::Create));
        assert!(has("tag", OpType::Create));
        assert!(has("shelf", OpType::Create));
        assert!(has("shelf_book", OpType::Create));
        let update = sync
            .get_unpushed_ops()
            .unwrap()
            .into_iter()
            .find(|o| o.entity_type == EntityType::Book && o.op_type == OpType::Update)
            .unwrap();
        let fields = update.fields.unwrap();
        assert_eq!(fields["title"], "Dune (Deluxe)");
        assert!(fields.get("_base").is_some());
    }

    fn request(json: serde_json::Value) -> BookEditRequest {
        serde_json::from_value(json).unwrap()
    }

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn general_tags(db: &Database, id: &Uuid) -> Vec<String> {
        let mut tags: Vec<String> = BookRepository::new(db)
            .get_book_tags_by_type(id, TagType::General)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        tags.sort();
        tags
    }

    fn shelf_names(db: &Database, id: &Uuid) -> Vec<String> {
        BookRepository::new(db)
            .get_book_shelves(id)
            .unwrap()
            .into_iter()
            .map(|s| s.name)
            .collect()
    }

    #[test]
    fn a_save_applies_metadata_tags_and_shelves_against_what_the_user_saw() {
        let db = db();
        let id = dune(&db);
        let repo = BookRepository::new(&db);
        repo.add_tag_to_book(&id, "desert").unwrap();
        create_shelf(&db, "Favorites").unwrap();
        // Meanwhile (a sync pull) another tag and shelf arrived; the user didn't see them.
        repo.add_tag_to_book(&id, "classic").unwrap();
        repo.add_book_to_shelf(&id, "Later").unwrap();

        let out = edit_book(
            &db,
            &id,
            &request(serde_json::json!({
                "edit": {"title": "Dune (Deluxe)", "language": null},
                "expected": {"title": "Dune", "language": "en"},
                "add_tags": ["SciFi"],
                "remove_tags": ["desert"],
                "join_shelves": ["Favorites"],
                "new_shelves": [" To Re-read "],
            })),
        )
        .unwrap();
        assert_eq!(out.changed, ["title", "language"]);
        assert!(out.tags_changed && out.shelves_changed);
        assert_eq!(general_tags(&db, &id), ["SciFi", "classic"]);
        assert_eq!(shelf_names(&db, &id), ["Favorites", "Later", "To Re-read"]);
    }

    #[test]
    fn a_value_changed_since_the_user_saw_it_fails_the_whole_save() {
        let db = db();
        let id = dune(&db);
        create_shelf(&db, "Favorites").unwrap();
        let save = |expected_title: &str, shelves: serde_json::Value| {
            edit_book(
                &db,
                &id,
                &request(serde_json::json!({
                    "edit": {"title": "Mine", "page_count": 500},
                    "expected": {"title": expected_title, "page_count": 412},
                    "add_tags": ["new"],
                    "join_shelves": shelves,
                })),
            )
        };
        assert!(matches!(
            save("Dune (theirs)", serde_json::json!([])),
            Err(DbError::Conflict(_))
        ));
        // A chosen shelf deleted meanwhile isn't recreated.
        assert!(matches!(
            save("Dune", serde_json::json!(["Gone"])),
            Err(DbError::Conflict(_))
        ));
        let book = BookRepository::new(&db).get_book(&id).unwrap();
        assert_eq!((book.title.as_str(), book.page_count), ("Dune", Some(412)));
        assert!(general_tags(&db, &id).is_empty());
        assert!(
            BookRepository::new(&db)
                .get_shelf_by_name("Gone")
                .unwrap()
                .is_none()
        );
        assert_eq!(provenance(&db, &id, "title").map(|p| p.1), Some(false));

        // Every edited field needs the value it had; omitted and null differ.
        let missing = edit_book(
            &db,
            &id,
            &request(serde_json::json!({"edit": {"subtitle": "X"}, "expected": {}})),
        );
        assert!(matches!(missing, Err(DbError::InvalidInput(_))));
        edit_book(
            &db,
            &id,
            &request(
                serde_json::json!({"edit": {"subtitle": "X"}, "expected": {"subtitle": null}}),
            ),
        )
        .unwrap();
    }

    #[test]
    fn expected_values_are_compared_as_stored() {
        let db = db();
        let id = dune(&db);
        db.conn
            .execute(
                "UPDATE books SET subtitle = '  spaced  ' WHERE id = ?1",
                [id.to_string()],
            )
            .unwrap();
        let save = |seen: &str| {
            edit_book(
                &db,
                &id,
                &request(serde_json::json!({
                    "edit": {"subtitle": "Tidy"},
                    "expected": {"subtitle": seen},
                })),
            )
        };
        assert!(matches!(save("spaced"), Err(DbError::Conflict(_))));
        save("  spaced  ").unwrap();
    }

    #[test]
    fn contributors_keep_one_order_with_authors_first() {
        let db = db();
        let id = dune(&db);
        let save = |authors: serde_json::Value, seen: serde_json::Value| {
            edit_book(
                &db,
                &id,
                &request(serde_json::json!({
                    "edit": {"authors": authors},
                    "expected": {"authors": seen},
                })),
            )
        };
        save(
            serde_json::json!([
                {"name": "John Schoenherr", "role": "illustrator"},
                {"name": "Frank Herbert"},
                {"name": "Brian Herbert"},
            ]),
            serde_json::json!([{"name": "Frank Herbert", "role": "author"}]),
        )
        .unwrap();
        let shown = current_contributors(&db, &id).unwrap();
        assert_eq!(
            shown,
            [
                ("Frank Herbert".to_string(), ContributorRole::Author),
                ("Brian Herbert".to_string(), ContributorRole::Author),
                ("John Schoenherr".to_string(), ContributorRole::Illustrator),
            ]
        );
        // What the details show is what a later edit expects: no false conflict.
        save(
            serde_json::json!([
                {"name": "Brian Herbert"},
                {"name": "Frank Herbert"},
                {"name": "John Schoenherr", "role": "illustrator"},
            ]),
            serde_json::json!([
                {"name": "Frank Herbert", "role": "author"},
                {"name": "Brian Herbert", "role": "author"},
                {"name": "John Schoenherr", "role": "illustrator"},
            ]),
        )
        .unwrap();
        assert_eq!(
            current_contributors(&db, &id).unwrap()[0].0,
            "Brian Herbert"
        );
    }

    #[test]
    fn shelf_names_resolve_exactly_then_by_case_and_refuse_ambiguity() {
        let db = db();
        let id = dune(&db);
        let repo = BookRepository::new(&db);
        repo.create_shelf("Later").unwrap();
        repo.create_shelf("LATER").unwrap();
        let add = |typed: &str| change_book_shelves(&db, &id, &[], &names(&[typed]), &[]);
        assert!(matches!(add("later"), Err(DbError::InvalidInput(_))));
        assert!(add("LATER").unwrap());
        assert_eq!(shelf_names(&db, &id), ["LATER"]);
        // Removing what isn't there does nothing.
        assert!(!change_book_shelves(&db, &id, &[], &[], &names(&["Later"])).unwrap());
        assert!(!change_book_tags(&db, &id, &[], &names(&["nope"])).unwrap());
        // Typed twice in one save, in different case: one new shelf.
        assert!(change_book_shelves(&db, &id, &[], &names(&["Next", "next"]), &[]).unwrap());
        assert_eq!(shelf_names(&db, &id), ["LATER", "Next"]);
    }

    #[test]
    fn removals_use_the_stored_name_and_roles_compare_as_stored() {
        let db = db();
        let id = dune(&db);
        BookRepository::new(&db)
            .add_tag_to_book(&id, "classic")
            .unwrap();
        // A tag stored with spaces (older CLI input) and a role stored as synced.
        db.conn
            .execute_batch(
                "INSERT INTO tags (id, name, tag_type, created_at)
                 VALUES ('01890000-0000-7000-8000-000000000001', ' classic ', 'general',
                         '2026-01-01T00:00:00Z');",
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO book_tags (book_id, tag_id)
                 VALUES (?1, '01890000-0000-7000-8000-000000000001')",
                [id.to_string()],
            )
            .unwrap();
        assert!(change_book_tags(&db, &id, &[], &names(&[" classic "])).unwrap());
        assert_eq!(general_tags(&db, &id), ["classic"]);

        db.conn
            .execute(
                "UPDATE book_authors SET role = 'Author' WHERE book_id = ?1",
                [id.to_string()],
            )
            .unwrap();
        let seen = serde_json::json!([{"name": "Frank Herbert", "role": "Author"}]);
        edit_book(
            &db,
            &id,
            &request(serde_json::json!({
                "edit": {"authors": [{"name": "Frank Herbert"}, {"name": "B"}]},
                "expected": {"authors": seen},
            })),
        )
        .unwrap();
        assert_eq!(
            stored_contributors(&db, &id).unwrap(),
            [
                ("Frank Herbert".to_string(), "author".to_string()),
                ("B".to_string(), "author".to_string())
            ]
        );

        // Sync changed a tag's spelling while the editor showed the old one.
        BookRepository::new(&db)
            .add_tag_to_book(&id, "Desert")
            .unwrap();
        db.conn
            .execute("UPDATE tags SET name = 'desert' WHERE name = 'Desert'", [])
            .unwrap();
        assert!(change_book_tags(&db, &id, &[], &names(&["Desert"])).unwrap());
        assert_eq!(general_tags(&db, &id), ["classic"]);
    }

    #[test]
    fn a_late_failure_with_sync_on_leaves_no_trace() {
        let db = db();
        let sync = SyncRepository::new(&db);
        sync.get_or_create_device("test").unwrap();
        let id = dune(&db);
        let ops = sync.count_unpushed_ops().unwrap();
        // The shelf step fails after the metadata, authors, and tags were written.
        db.conn
            .execute_batch(
                "CREATE TRIGGER fail BEFORE INSERT ON book_shelves
                 BEGIN SELECT RAISE(ABORT, 'simulated failure'); END;",
            )
            .unwrap();
        let err = edit_book(
            &db,
            &id,
            &request(serde_json::json!({
                "edit": {"title": "Changed", "authors": [{"name": "Someone"}]},
                "expected": {"title": "Dune", "authors": [{"name": "Frank Herbert"}]},
                "add_tags": ["new"],
                "new_shelves": ["Fresh"],
            })),
        );
        assert!(err.is_err());
        let book = BookRepository::new(&db).get_book(&id).unwrap();
        assert_eq!(book.title, "Dune");
        assert_eq!(
            current_contributors(&db, &id).unwrap()[0].0,
            "Frank Herbert"
        );
        assert!(general_tags(&db, &id).is_empty());
        assert!(
            BookRepository::new(&db)
                .get_shelf_by_name("Fresh")
                .unwrap()
                .is_none()
        );
        assert_eq!(provenance(&db, &id, "title").map(|p| p.1), Some(false));
        assert_eq!(sync.count_unpushed_ops().unwrap(), ops);
    }

    #[test]
    fn adding_an_owned_isbn_from_a_lookup_keeps_the_users_edits() {
        let db = db();
        let id = add_book_full(
            &db,
            &NewBook {
                title: "Dune".to_string(),
                isbns: vec!["9780441172719".to_string()],
                ..Default::default()
            },
        )
        .unwrap()
        .book_id;
        update_book_metadata(&db, &id, &edit(serde_json::json!({"title": "My Dune"}))).unwrap();
        let lookup = add_book_full(
            &db,
            &NewBook {
                title: "Dune (Open Library)".to_string(),
                page_count: Some(999),
                isbns: vec!["0441172717".to_string()],
                source: crate::NewBookSource::OpenLibrary,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!lookup.created);
        assert_eq!(lookup.book_id, id);
        let book = BookRepository::new(&db).get_book(&id).unwrap();
        assert_eq!((book.title.as_str(), book.page_count), ("My Dune", None));
        assert_eq!(
            provenance(&db, &id, "title"),
            Some(("user".to_string(), true))
        );
    }
}
