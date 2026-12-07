//! The device-local cover cache index (R-06): which key a book's cover is fetched by, and
//! whether it is cached, missing from Open Library, or to be retried.
//!
//! Candidates, in order: the Open Library cover ID the book was added with (`id:`), its edition
//! key (`olid:`, from provenance until #215), and one ISBN (`isbn:`, ISBN-13 preferred; Open
//! Library rate-limits these). A key moves on to the next candidate only when Open Library
//! says it has no cover; throttling and errors retry the same key later. Nothing here is
//! synced or backed up.

use chrono::{DateTime, Duration, Utc};
use rusqlite::{OptionalExtension, params};
use serde::Serialize;
use uuid::Uuid;

use crate::{Database, DbError};

/// How long "no cover" is believed before asking again.
pub const NO_COVER_RECHECK_DAYS: i64 = 30;

/// What the app should do for a book's cover.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum CoverState {
    /// Show `file_name` from the cover cache (if the file is gone, fetch `source` again).
    Cached {
        source: String,
        hash: String,
        file_name: String,
    },
    /// Open Library has no cover for any of the book's keys (placeholder).
    None,
    /// A fetch failed or was throttled; try again after `retry_at`.
    Wait { retry_at: DateTime<Utc> },
    /// Fetch the cover by `key`.
    Fetch { key: String },
    /// Nothing to fetch by (no identifiers), or the book is gone (placeholder).
    Unavailable,
}

/// The result of a fetch, to record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CoverResult {
    Saved {
        hash: String,
        file_name: String,
    },
    NoCover,
    /// Throttled, a server error, or an unusable image: retry after `retry_at`.
    Failed {
        retry_at: DateTime<Utc>,
    },
}

#[derive(Debug, Default)]
struct Row {
    source: Option<String>,
    state: String,
    hash: Option<String>,
    file_name: Option<String>,
    missed: Vec<String>,
    retry_at: Option<DateTime<Utc>>,
}

/// The keys a live book's cover can be fetched by, best first; `None` for a missing or deleted
/// book.
pub fn cover_candidates(db: &Database, book_id: &Uuid) -> Result<Option<Vec<String>>, DbError> {
    let id = book_id.to_string();
    let live: Option<bool> = db
        .conn
        .query_row(
            "SELECT deleted_at IS NULL FROM books WHERE id = ?1",
            [&id],
            |r| r.get(0),
        )
        .optional()?;
    if live != Some(true) {
        return Ok(None);
    }
    let mut keys = Vec::new();
    let hint: Option<i64> = db
        .conn
        .query_row(
            "SELECT cover_id_hint FROM covers WHERE book_id = ?1",
            [&id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    if let Some(hint) = hint.filter(|h| *h > 0) {
        keys.push(format!("id:{hint}"));
    }
    let edition: Option<String> = db
        .conn
        .query_row(
            "SELECT source FROM metadata_provenance
             WHERE book_id = ?1 AND field_name = 'openlibrary_edition'",
            [&id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(olid) = edition
        .as_deref()
        .and_then(|s| s.strip_prefix("open_library:/books/"))
        .filter(|k| is_edition_id(k))
    {
        keys.push(format!("olid:{olid}"));
    }
    let isbn: Option<String> = db
        .conn
        .query_row(
            "SELECT isbn FROM isbns WHERE book_id = ?1 ORDER BY length(isbn) DESC, isbn LIMIT 1",
            [&id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(isbn) = isbn {
        keys.push(format!("isbn:{isbn}"));
    }
    Ok(Some(keys))
}

fn is_edition_id(key: &str) -> bool {
    key.strip_prefix("OL")
        .and_then(|k| k.strip_suffix('M'))
        .is_some_and(|d| !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()))
}

fn load(db: &Database, book_id: &Uuid) -> Result<Option<Row>, DbError> {
    db.conn
        .query_row(
            "SELECT source, state, hash, file_name, missed, retry_at
             FROM covers WHERE book_id = ?1",
            [book_id.to_string()],
            |r| {
                Ok(Row {
                    source: r.get(0)?,
                    state: r.get(1)?,
                    hash: r.get(2)?,
                    file_name: r.get(3)?,
                    missed: serde_json::from_str(&r.get::<_, String>(4)?).unwrap_or_default(),
                    retry_at: r.get::<_, Option<String>>(5)?.as_deref().and_then(parse),
                })
            },
        )
        .optional()
        .map_err(Into::into)
}

fn parse(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

/// What to do for a book's cover now.
pub fn cover_state(db: &Database, book_id: &Uuid) -> Result<CoverState, DbError> {
    cover_state_at(db, book_id, Utc::now())
}

fn cover_state_at(
    db: &Database,
    book_id: &Uuid,
    now: DateTime<Utc>,
) -> Result<CoverState, DbError> {
    let Some(candidates) = cover_candidates(db, book_id)? else {
        return Ok(CoverState::Unavailable);
    };
    if candidates.is_empty() {
        return Ok(CoverState::Unavailable);
    }
    let row = load(db, book_id)?.unwrap_or_default();
    if row.state == "cached"
        && let (Some(source), Some(hash), Some(file_name)) =
            (&row.source, &row.hash, &row.file_name)
        && candidates.contains(source)
    {
        return Ok(CoverState::Cached {
            source: source.clone(),
            hash: hash.clone(),
            file_name: file_name.clone(),
        });
    }
    // "No cover" answers expire, so a cover added to Open Library later is found.
    let misses_expired = row.state == "none" && row.retry_at.is_none_or(|r| r <= now);
    let remaining: Vec<&String> = candidates
        .iter()
        .filter(|k| misses_expired || !row.missed.contains(k))
        .collect();
    let Some(next) = remaining.first() else {
        return Ok(CoverState::None);
    };
    if row.state == "failed"
        && let (Some(source), Some(retry_at)) = (&row.source, row.retry_at)
        && retry_at > now
        && remaining.contains(&source)
    {
        return Ok(CoverState::Wait { retry_at });
    }
    Ok(CoverState::Fetch {
        key: (*next).clone(),
    })
}

/// States for several books (one call for a screenful of covers). Unknown IDs are unavailable.
pub fn cover_states(db: &Database, book_ids: &[Uuid]) -> Result<Vec<(Uuid, CoverState)>, DbError> {
    book_ids
        .iter()
        .map(|id| cover_state(db, id).map(|s| (*id, s)))
        .collect()
}

/// Record a fetch by `key`. Ignored (returns false) for a deleted book or a key that is no
/// longer one of its candidates (the book changed while the fetch ran).
pub fn record_cover(
    db: &Database,
    book_id: &Uuid,
    key: &str,
    result: &CoverResult,
) -> Result<bool, DbError> {
    record_cover_at(db, book_id, key, result, Utc::now())
}

fn record_cover_at(
    db: &Database,
    book_id: &Uuid,
    key: &str,
    result: &CoverResult,
    now: DateTime<Utc>,
) -> Result<bool, DbError> {
    let Some(candidates) = cover_candidates(db, book_id)? else {
        return Ok(false);
    };
    if !candidates.iter().any(|c| c == key) {
        return Ok(false);
    }
    let row = load(db, book_id)?.unwrap_or_default();
    let mut missed = if row.state == "none" && row.retry_at.is_none_or(|r| r <= now) {
        Vec::new()
    } else {
        row.missed
    };
    let (state, hash, file_name, retry_at) = match result {
        CoverResult::Saved { hash, file_name } => {
            if !is_cache_file_name(file_name) {
                return Err(DbError::InvalidInput(format!(
                    "\"{file_name}\" isn't a cover file"
                )));
            }
            (
                "cached",
                Some(hash.as_str()),
                Some(file_name.as_str()),
                None,
            )
        }
        CoverResult::NoCover => {
            if !missed.iter().any(|m| m == key) {
                missed.push(key.to_string());
            }
            if candidates.iter().all(|c| missed.contains(c)) {
                (
                    "none",
                    None,
                    None,
                    Some(now + Duration::days(NO_COVER_RECHECK_DAYS)),
                )
            } else {
                ("pending", None, None, None)
            }
        }
        CoverResult::Failed { retry_at } => ("failed", None, None, Some(*retry_at)),
    };
    let missed = serde_json::to_string(&missed).unwrap_or_else(|_| "[]".into());
    db.conn.execute(
        "INSERT INTO covers (book_id, source, state, hash, file_name, missed, checked_at, retry_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT (book_id) DO UPDATE SET
             source = excluded.source, state = excluded.state, hash = excluded.hash,
             file_name = excluded.file_name, missed = excluded.missed,
             checked_at = excluded.checked_at, retry_at = excluded.retry_at",
        params![
            book_id.to_string(),
            key,
            state,
            hash,
            file_name,
            missed,
            now.to_rfc3339(),
            retry_at.map(|r| r.to_rfc3339()),
        ],
    )?;
    Ok(true)
}

/// Remember the Open Library cover ID a book was added with (its first candidate).
pub(crate) fn set_cover_hint(db: &Database, book_id: &Uuid, cover_id: i64) -> Result<(), DbError> {
    db.conn.execute(
        "INSERT INTO covers (book_id, cover_id_hint) VALUES (?1, ?2)
         ON CONFLICT (book_id) DO UPDATE SET cover_id_hint = excluded.cover_id_hint",
        params![book_id.to_string(), cover_id],
    )?;
    Ok(())
}

/// The cache files the index refers to (anything else in the cache can be pruned).
pub fn referenced_cover_files(db: &Database) -> Result<std::collections::HashSet<String>, DbError> {
    // Only live books: a deleted book's cover can go.
    let mut stmt = db.conn.prepare(
        "SELECT c.file_name FROM covers c JOIN books b ON b.id = c.book_id
         WHERE c.file_name IS NOT NULL AND b.deleted_at IS NULL",
    )?;
    let names = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<Result<_, _>>()?;
    Ok(names)
}

/// A temporary file the cover cache writes while saving: `.<64 hex>.<pid>.<nanos>.tmp`.
pub fn is_cache_temp_name(name: &str) -> bool {
    let Some(rest) = name.strip_prefix('.').and_then(|n| n.strip_suffix(".tmp")) else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    match rest.split('.').collect::<Vec<_>>().as_slice() {
        [hash, pid, nanos] => {
            hash.len() == 64
                && hash
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                && digits(pid)
                && digits(nanos)
        }
        _ => false,
    }
}

/// A file name the cover cache writes: `<64 hex>.jpg|png`.
pub fn is_cache_file_name(name: &str) -> bool {
    let Some((hash, ext)) = name.split_once('.') else {
        return false;
    };
    hash.len() == 64
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        && matches!(ext, "jpg" | "png")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{BookRepository, NewBook, NewBookSource, add_book_full};

    const HASH: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn saved() -> CoverResult {
        CoverResult::Saved {
            hash: HASH.into(),
            file_name: format!("{HASH}.jpg"),
        }
    }

    fn book(db: &Database, isbns: &[&str], edition: Option<&str>, cover_id: Option<i64>) -> Uuid {
        add_book_full(
            db,
            &NewBook {
                title: "Dune".into(),
                isbns: isbns.iter().map(|s| s.to_string()).collect(),
                source: if edition.is_some() {
                    NewBookSource::OpenLibrary
                } else {
                    NewBookSource::User
                },
                openlibrary_edition_key: edition.map(str::to_string),
                cover_id,
                ..NewBook::default()
            },
        )
        .unwrap()
        .book_id
    }

    #[test]
    fn candidates_prefer_the_cover_id_then_the_edition_then_one_isbn() {
        let db = Database::open_in_memory().unwrap();
        let full = book(
            &db,
            &["0441172717"],
            Some("/books/OL22597282M"),
            Some(8231856),
        );
        assert_eq!(
            cover_candidates(&db, &full).unwrap().unwrap(),
            ["id:8231856", "olid:OL22597282M", "isbn:9780441172719"]
        );
        let manual = book(&db, &[], None, None);
        assert_eq!(
            cover_candidates(&db, &manual).unwrap().unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(cover_state(&db, &manual).unwrap(), CoverState::Unavailable);
        assert_eq!(
            cover_state(&db, &Uuid::now_v7()).unwrap(),
            CoverState::Unavailable
        );
    }

    #[test]
    fn a_miss_moves_to_the_next_key_and_all_misses_mean_no_cover_for_a_while() {
        let db = Database::open_in_memory().unwrap();
        let id = book(&db, &["9780441172719"], Some("/books/OL22597282M"), None);
        assert_eq!(
            cover_state(&db, &id).unwrap(),
            CoverState::Fetch {
                key: "olid:OL22597282M".into()
            }
        );
        assert!(record_cover(&db, &id, "olid:OL22597282M", &CoverResult::NoCover).unwrap());
        assert_eq!(
            cover_state(&db, &id).unwrap(),
            CoverState::Fetch {
                key: "isbn:9780441172719".into()
            }
        );
        record_cover(&db, &id, "isbn:9780441172719", &CoverResult::NoCover).unwrap();
        assert_eq!(cover_state(&db, &id).unwrap(), CoverState::None);

        let later = Utc::now() + Duration::days(NO_COVER_RECHECK_DAYS + 1);
        assert_eq!(
            cover_state_at(&db, &id, later).unwrap(),
            CoverState::Fetch {
                key: "olid:OL22597282M".into()
            },
            "asked again after a month"
        );
    }

    #[test]
    fn failures_wait_and_do_not_skip_the_key() {
        let db = Database::open_in_memory().unwrap();
        let id = book(&db, &["9780441172719"], None, Some(7));
        let retry_at = Utc::now() + Duration::minutes(5);
        record_cover(&db, &id, "id:7", &CoverResult::Failed { retry_at }).unwrap();
        let state = cover_state(&db, &id).unwrap();
        assert!(
            matches!(state, CoverState::Wait { retry_at: r } if (r - retry_at).num_seconds() == 0),
            "{state:?}"
        );
        let later = Utc::now() + Duration::minutes(6);
        assert_eq!(
            cover_state_at(&db, &id, later).unwrap(),
            CoverState::Fetch { key: "id:7".into() }
        );
    }

    #[test]
    fn a_saved_cover_is_cached_while_its_key_still_applies() {
        let db = Database::open_in_memory().unwrap();
        let id = book(&db, &["9780441172719"], None, None);
        record_cover(&db, &id, "isbn:9780441172719", &saved()).unwrap();
        assert!(matches!(
            cover_state(&db, &id).unwrap(),
            CoverState::Cached { .. }
        ));
        assert_eq!(referenced_cover_files(&db).unwrap().len(), 1);

        // The ISBN was removed: the cached cover no longer applies.
        db.conn.execute("DELETE FROM isbns", []).unwrap();
        assert_eq!(cover_state(&db, &id).unwrap(), CoverState::Unavailable);
    }

    #[test]
    fn stale_and_unsafe_records_are_refused() {
        let db = Database::open_in_memory().unwrap();
        let id = book(&db, &["9780441172719"], None, None);
        assert!(
            !record_cover(&db, &id, "olid:OL1M", &saved()).unwrap(),
            "not a candidate"
        );
        let unsafe_name = CoverResult::Saved {
            hash: HASH.into(),
            file_name: "../../evil.jpg".into(),
        };
        assert!(record_cover(&db, &id, "isbn:9780441172719", &unsafe_name).is_err());

        BookRepository::new(&db).delete_book(&id).unwrap();
        assert!(
            !record_cover(&db, &id, "isbn:9780441172719", &saved()).unwrap(),
            "deleted"
        );
        assert_eq!(cover_state(&db, &id).unwrap(), CoverState::Unavailable);
    }

    #[test]
    fn a_deleted_books_cover_is_no_longer_referenced() {
        let db = Database::open_in_memory().unwrap();
        let id = book(&db, &["9780441172719"], None, None);
        record_cover(&db, &id, "isbn:9780441172719", &saved()).unwrap();
        assert_eq!(referenced_cover_files(&db).unwrap().len(), 1);
        BookRepository::new(&db).delete_book(&id).unwrap();
        assert!(referenced_cover_files(&db).unwrap().is_empty());
    }

    #[test]
    fn temp_names_match_only_the_cache_writer() {
        assert!(is_cache_temp_name(&format!(".{HASH}.123.456789.tmp")));
        for other in [
            ".x.tmp".to_string(),
            ".backup.tmp".to_string(),
            format!(".{HASH}.tmp"),
            format!("{HASH}.1.2.tmp"),
        ] {
            assert!(!is_cache_temp_name(&other), "{other}");
        }
    }

    #[test]
    fn the_index_is_device_local() {
        let db = Database::open_in_memory().unwrap();
        crate::SyncRepository::new(&db)
            .get_or_create_device("test")
            .unwrap();
        let id = book(&db, &["9780441172719"], Some("/books/OL22597282M"), Some(9));
        record_cover(&db, &id, "id:9", &saved()).unwrap();
        let ops: Vec<String> = db
            .conn
            .prepare("SELECT fields_json FROM sync_ops WHERE entity_type = 'book'")
            .unwrap()
            .query_map([], |r| r.get::<_, Option<String>>(0))
            .unwrap()
            .filter_map(|r| r.unwrap())
            .collect();
        assert!(!ops.is_empty());
        assert!(ops.iter().all(|f| !f.contains("cover")), "{ops:?}");

        // Snapshots (fresh-device bootstrap) carry no cover cache data either.
        let mut book = toku_core::Book::new("With a cover");
        // Not hex, so it can't turn up by chance in the snapshot's UUIDs and HLCs.
        book.cover_hash = Some("cover-zzz".into());
        BookRepository::new(&db).create_book(&book).unwrap();
        let snapshot = crate::SnapshotRepository::new(&db)
            .export_snapshot(Uuid::now_v7(), "0")
            .unwrap();
        let json = serde_json::to_string(&snapshot).unwrap();
        assert!(!json.contains("cover_hash"), "{json}");
        assert!(!json.contains("cover-zzz"));

        // A hard delete (as a replace restore does) takes the index row with it.
        db.conn
            .execute("DELETE FROM books WHERE id = ?1", [id.to_string()])
            .unwrap();
        let rows: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM covers", [], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 0);
    }

    #[test]
    fn cache_file_names_are_strict() {
        assert!(is_cache_file_name(&format!("{HASH}.jpg")));
        assert!(is_cache_file_name(&format!("{HASH}.png")));
        for bad in [
            "x.jpg",
            "../a.jpg",
            &format!("{HASH}.gif"),
            &format!("{}.jpg", HASH.to_uppercase()),
        ] {
            assert!(!is_cache_file_name(bad), "{bad}");
        }
    }
}
