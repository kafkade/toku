//! Adding a book with full metadata (R-04, R-05): from an Open Library preview the app may have
//! edited, or from manual entry offline.
//!
//! The add is one atomic write: the book, its authors in order, every ISBN in both forms, the
//! initial reading status (Reading also opens a session), and per-field provenance. A failure at
//! any step leaves nothing behind, including the sync Create op.
//!
//! Duplicates are found by ISBN across both forms (a book stored with an ISBN-10 is found by its
//! ISBN-13 and the reverse): if a live book owns any of the ISBNs, nothing is written and that
//! book's ID is returned. ISBNs still held by deleted books move to the new book, so a deleted
//! book never comes back as a duplicate and the new book really stores its ISBNs.

use std::collections::BTreeMap;

use chrono::Utc;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use toku_core::{Author, Book, BookFormat, ContributorRole, Isbn, ReadingSession, ReadingStatus};
use uuid::Uuid;

use crate::reading::SavepointGuard;
use crate::repo::emit_isbn;
use crate::{BookRepository, Database, DbError, SyncRepository};

/// Where a new book's metadata came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewBookSource {
    /// Typed in by the user.
    #[default]
    User,
    /// An Open Library edition (possibly edited; see `user_edited`).
    OpenLibrary,
}

/// A book to add, as the apps submit it. Every Open Library preview carries one, ready to send
/// back unchanged or after the user edits some fields.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct NewBook {
    pub title: String,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    /// The authors came from the work because the edition lists none.
    pub authors_from_work: bool,
    pub page_count: Option<i32>,
    pub duration_minutes: Option<i32>,
    /// `physical` (default), `ebook`, or `audiobook`.
    pub format: Option<String>,
    pub pub_date: Option<String>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub isbns: Vec<String>,
    /// `want-to-read` (default), `reading` (opens a session), or `read` (no finish date is
    /// invented).
    pub status: Option<String>,
    pub source: NewBookSource,
    /// Fields the user changed from the Open Library values; their provenance is the user.
    pub user_edited: Vec<String>,
    pub openlibrary_edition_key: Option<String>,
    pub openlibrary_work_key: Option<String>,
    /// Open Library's cover ID for the edition (fetching the cover by it isn't rate-limited).
    pub cover_id: Option<i64>,
}

/// The result of an add: the new book, or the library's existing copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddOutcome {
    pub book_id: Uuid,
    /// False when a live book already owns one of the ISBNs and nothing was written.
    pub created: bool,
}

/// Fields a `NewBook` can mark as edited by the user.
const EDITABLE_FIELDS: &[&str] = &[
    "title",
    "subtitle",
    "authors",
    "page_count",
    "duration_minutes",
    "format",
    "pub_date",
    "language",
    "description",
    "isbns",
];

/// Add a book with its metadata, or return the live book that already owns one of its ISBNs.
pub fn add_book_full(db: &Database, new: &NewBook) -> Result<AddOutcome, DbError> {
    let book = validated_book(new)?;
    let authors = clean_authors(&new.authors);
    let aliases = isbn_aliases(&new.isbns)?;
    for field in &new.user_edited {
        if !EDITABLE_FIELDS.contains(&field.as_str()) {
            return Err(invalid(format!("\"{field}\" isn't a book field.")));
        }
    }
    let edition_key = new
        .openlibrary_edition_key
        .as_deref()
        .map(|k| ol_key(k, "/books/", 'M'))
        .transpose()?;
    let work_key = new
        .openlibrary_work_key
        .as_deref()
        .map(|k| ol_key(k, "/works/", 'W'))
        .transpose()?;

    if new.cover_id.is_some_and(|id| id <= 0) {
        return Err(invalid("A cover ID must be a positive number.".to_string()));
    }

    let guard = SavepointGuard::begin(&db.conn)?;
    let mut live = Vec::new();
    for alias in &aliases {
        if let Some((owner, deleted)) = isbn_owner(db, alias)?
            && !deleted
            && !live.contains(&owner)
        {
            live.push(owner);
        }
    }
    match live.as_slice() {
        [] => {}
        [existing] => {
            guard.release()?;
            return Ok(AddOutcome {
                book_id: *existing,
                created: false,
            });
        }
        _ => {
            return Err(invalid(
                "These ISBNs belong to different books in your library.".to_string(),
            ));
        }
    }

    let repo = BookRepository::new(db);
    repo.create_book(&book)?;
    for (position, name) in authors.iter().enumerate() {
        repo.add_book_author(
            &Author::new(name.as_str()),
            &book.id,
            ContributorRole::Author,
            position as i32,
        )?;
    }
    if book.status == ReadingStatus::Reading {
        let mut session = ReadingSession::new(book.id);
        session.started_at = Some(book.created_at);
        repo.create_reading_session(&session)?;
    }
    for alias in &aliases {
        match isbn_owner(db, alias)? {
            // Only deleted books can still own an alias here.
            Some(_) => db.conn.execute(
                "UPDATE isbns SET book_id = ?1 WHERE isbn = ?2",
                params![book.id.to_string(), alias],
            )?,
            None => db.conn.execute(
                "INSERT INTO isbns (isbn, book_id) VALUES (?1, ?2)",
                params![alias, book.id.to_string()],
            )?,
        };
        emit_isbn(&SyncRepository::new(db), alias, &book.id)?;
    }

    let now = Utc::now().to_rfc3339();
    let source = match new.source {
        NewBookSource::User => "user",
        NewBookSource::OpenLibrary => "open_library",
    };
    let provided: [(&str, bool); 9] = [
        ("title", true),
        ("subtitle", book.subtitle.is_some()),
        ("authors", !authors.is_empty()),
        ("page_count", book.page_count.is_some()),
        ("duration_minutes", book.duration_minutes.is_some()),
        ("pub_date", book.pub_date.is_some()),
        ("language", book.language.is_some()),
        ("description", book.description.is_some()),
        ("isbns", !aliases.is_empty()),
    ];
    let edited = |field: &str| new.user_edited.iter().any(|f| f == field);
    for (field, present) in provided {
        // A field the user cleared is still the user's choice.
        let edited = edited(field);
        if !present && !edited {
            continue;
        }
        let field_source = if edited {
            "user"
        } else if field == "authors" && new.authors_from_work && source == "open_library" {
            "open_library_work"
        } else {
            source
        };
        upsert_provenance(db, &book.id, field, field_source, &now, edited)?;
    }
    // The format is always the user's choice.
    upsert_provenance(db, &book.id, "format", "user", &now, edited("format"))?;
    if let Some(key) = &edition_key {
        let src = format!("open_library:{key}");
        upsert_provenance(db, &book.id, "openlibrary_edition", &src, &now, false)?;
    }
    if let Some(key) = &work_key {
        let src = format!("open_library:{key}");
        upsert_provenance(db, &book.id, "openlibrary_work", &src, &now, false)?;
    }
    if let Some(cover_id) = new.cover_id {
        crate::covers::set_cover_hint(db, &book.id, cover_id)?;
    }

    guard.release()?;
    Ok(AddOutcome {
        book_id: book.id,
        created: true,
    })
}

/// The live book owning each of `isbns`, checking both ISBN forms. Keys are the ISBNs exactly
/// as given. ISBNs that aren't valid or aren't owned are left out, and so is an ISBN whose two
/// forms belong to different books (adding it is rejected with an explanation).
pub fn find_owned_isbns(
    db: &Database,
    isbns: &[String],
) -> Result<BTreeMap<String, Uuid>, DbError> {
    let mut owned = BTreeMap::new();
    for input in isbns {
        let Ok(aliases) = isbn_aliases(std::slice::from_ref(input)) else {
            continue;
        };
        let mut owners = Vec::new();
        for alias in aliases {
            if let Some((owner, false)) = isbn_owner(db, &alias)?
                && !owners.contains(&owner)
            {
                owners.push(owner);
            }
        }
        if let [owner] = owners[..] {
            owned.insert(input.clone(), owner);
        }
    }
    Ok(owned)
}

/// Every live book owning any of `isbns`, checking both forms of each, without duplicates and
/// in first-seen order. Unlike [`find_owned_isbns`], an ISBN whose two forms belong to
/// different books yields both, so callers can tell a match from an ambiguous one.
pub fn live_isbn_owners(db: &Database, isbns: &[Isbn]) -> Result<Vec<Uuid>, DbError> {
    let mut owners = Vec::new();
    for isbn in isbns {
        for alias in std::iter::once(isbn.to_isbn13()).chain(isbn.to_isbn10()) {
            if let Some((owner, false)) = isbn_owner(db, &alias)?
                && !owners.contains(&owner)
            {
                owners.push(owner);
            }
        }
    }
    Ok(owners)
}

/// Store `isbn` for `book_id`, taking it over from a deleted book that still holds it (as adding
/// a book does). Returns false, writing nothing, when a live book already owns it.
pub fn claim_isbn(db: &Database, isbn: &str, book_id: &Uuid) -> Result<bool, DbError> {
    match isbn_owner(db, isbn)? {
        Some((owner, _)) if owner == *book_id => Ok(true),
        Some((_, false)) => Ok(false),
        Some((_, true)) => {
            db.conn.execute(
                "UPDATE isbns SET book_id = ?1 WHERE isbn = ?2",
                params![book_id.to_string(), isbn],
            )?;
            emit_isbn(&SyncRepository::new(db), isbn, book_id)?;
            Ok(true)
        }
        None => {
            db.conn.execute(
                "INSERT INTO isbns (isbn, book_id) VALUES (?1, ?2)",
                params![isbn, book_id.to_string()],
            )?;
            emit_isbn(&SyncRepository::new(db), isbn, book_id)?;
            Ok(true)
        }
    }
}

fn invalid(message: String) -> DbError {
    DbError::InvalidInput(message)
}

pub(crate) fn clean(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

fn clean_authors(authors: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for name in authors.iter().map(|a| a.trim()).filter(|a| !a.is_empty()) {
        if !out.iter().any(|o| o == name) {
            out.push(name.to_string());
        }
    }
    out
}

fn validated_book(new: &NewBook) -> Result<Book, DbError> {
    let title = new.title.trim();
    if title.is_empty() {
        return Err(invalid("A book needs a title.".to_string()));
    }
    let mut book = Book::new(title);
    book.subtitle = clean(&new.subtitle);
    book.description = clean(&new.description);
    book.pub_date = clean(&new.pub_date);
    book.language = clean(&new.language);
    if let Some(pages) = new.page_count {
        if pages <= 0 {
            return Err(invalid("The page count must be more than 0.".to_string()));
        }
        book.page_count = Some(pages);
    }
    if let Some(minutes) = new.duration_minutes {
        if minutes <= 0 {
            return Err(invalid(
                "The length must be more than 0 minutes.".to_string(),
            ));
        }
        book.duration_minutes = Some(minutes);
    }
    if let Some(format) = clean(&new.format) {
        book.format = format
            .parse::<BookFormat>()
            .map_err(|_| invalid(format!("\"{format}\" isn't a book format.")))?;
    }
    book.status = match clean(&new.status).as_deref() {
        None | Some("want-to-read") => ReadingStatus::WantToRead,
        Some("reading") => ReadingStatus::Reading,
        Some("read") => ReadingStatus::Read,
        Some(other) => {
            return Err(invalid(format!(
                "A new book can be Want to Read, Reading, or Read, not \"{other}\"."
            )));
        }
    };
    Ok(book)
}

/// Every stored form of `isbns`: the ISBN-13 and, for 978 ISBNs, the ISBN-10. Order follows the
/// input; duplicates are dropped.
fn isbn_aliases(isbns: &[String]) -> Result<Vec<String>, DbError> {
    let mut out: Vec<String> = Vec::new();
    for raw in isbns {
        let isbn = Isbn::parse_strict(raw)
            .map_err(|_| invalid(format!("\"{raw}\" isn't a valid ISBN.")))?;
        for alias in std::iter::once(isbn.to_isbn13()).chain(isbn.to_isbn10()) {
            if !out.contains(&alias) {
                out.push(alias);
            }
        }
    }
    Ok(out)
}

/// The book an ISBN is stored for, and whether that book is deleted.
fn isbn_owner(db: &Database, isbn: &str) -> Result<Option<(Uuid, bool)>, DbError> {
    let row: Option<(String, bool)> = db
        .conn
        .query_row(
            "SELECT b.id, b.deleted_at IS NOT NULL FROM isbns i JOIN books b ON b.id = i.book_id
             WHERE i.isbn = ?1",
            [isbn],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(id, deleted)| {
        Uuid::parse_str(&id)
            .map(|id| (id, deleted))
            .map_err(|e| DbError::InvalidOperation(format!("bad book id {id}: {e}")))
    })
    .transpose()
}

/// Validate an Open Library key (`/books/OL…M` or `/works/OL…W`, with or without the prefix).
fn ol_key(key: &str, prefix: &str, suffix: char) -> Result<String, DbError> {
    let id = key.trim().strip_prefix(prefix).unwrap_or(key.trim());
    let digits = id
        .strip_prefix("OL")
        .and_then(|rest| rest.strip_suffix(suffix));
    match digits {
        Some(d) if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) => {
            Ok(format!("{prefix}{id}"))
        }
        _ => Err(invalid(format!("\"{key}\" isn't an Open Library key."))),
    }
}

/// Record where a field came from, replacing an earlier row (for example the `sync` row a Book
/// Create writes in an enrolled library) but leaving its sync clock alone.
pub(crate) fn upsert_provenance(
    db: &Database,
    book_id: &Uuid,
    field: &str,
    source: &str,
    date: &str,
    user_override: bool,
) -> Result<(), DbError> {
    db.conn.execute(
        "INSERT INTO metadata_provenance (book_id, field_name, source, source_date, is_user_override)
         VALUES (?1, ?2, ?3, ?4, ?5)
         ON CONFLICT (book_id, field_name) DO UPDATE SET
             source = excluded.source,
             source_date = excluded.source_date,
             is_user_override = excluded.is_user_override",
        params![book_id.to_string(), field, source, date, user_override],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{SyncRepository, book_detail};

    fn db() -> Database {
        Database::open_in_memory().unwrap()
    }

    fn dune() -> NewBook {
        NewBook {
            title: "Dune".into(),
            authors: vec!["Frank Herbert".into(), " ".into(), "Frank Herbert".into()],
            page_count: Some(535),
            language: Some("eng".into()),
            isbns: vec!["9780441172719".into()],
            source: NewBookSource::OpenLibrary,
            openlibrary_edition_key: Some("/books/OL22597282M".into()),
            openlibrary_work_key: Some("OL893414W".into()),
            ..NewBook::default()
        }
    }

    fn provenance(db: &Database, id: &Uuid) -> BTreeMap<String, (String, bool)> {
        let mut stmt = db
            .conn
            .prepare(
                "SELECT field_name, source, is_user_override FROM metadata_provenance
                 WHERE book_id = ?1",
            )
            .unwrap();
        stmt.query_map([id.to_string()], |r| {
            Ok((r.get(0)?, (r.get(1)?, r.get(2)?)))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    fn count(db: &Database, sql: &str) -> i64 {
        db.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn adds_the_book_with_authors_isbns_and_provenance() {
        let db = db();
        let mut new = dune();
        new.authors.push("Brian Herbert".into());
        new.user_edited = vec!["page_count".into()];
        let out = add_book_full(&db, &new).unwrap();
        assert!(out.created);

        let detail = book_detail(&db, &out.book_id).unwrap();
        assert_eq!(detail.book.title, "Dune");
        assert_eq!(detail.book.authors, ["Frank Herbert", "Brian Herbert"]);
        assert_eq!(detail.isbns, ["0441172717", "9780441172719"]);
        assert_eq!(detail.book.page_count, Some(535));
        assert_eq!(detail.book.language.as_deref(), Some("eng"));

        let prov = provenance(&db, &out.book_id);
        assert_eq!(prov["title"], ("open_library".into(), false));
        assert_eq!(prov["page_count"], ("user".into(), true));
        assert_eq!(prov["format"], ("user".into(), false));
        assert_eq!(
            prov["openlibrary_edition"],
            ("open_library:/books/OL22597282M".into(), false)
        );
        assert_eq!(
            prov["openlibrary_work"],
            ("open_library:/works/OL893414W".into(), false)
        );
        assert!(!prov.contains_key("subtitle"));
    }

    #[test]
    fn a_manual_book_needs_only_a_title() {
        let db = db();
        let out = add_book_full(
            &db,
            &NewBook {
                title: "  Notebook ".into(),
                ..NewBook::default()
            },
        )
        .unwrap();
        let detail = book_detail(&db, &out.book_id).unwrap();
        assert_eq!(detail.book.title, "Notebook");
        assert!(detail.isbns.is_empty());
        assert_eq!(provenance(&db, &out.book_id)["title"].0, "user");
    }

    #[test]
    fn cleared_and_changed_fields_are_user_overrides() {
        let db = db();
        let mut new = dune();
        new.authors.clear();
        new.format = Some("ebook".into());
        new.user_edited = vec!["subtitle".into(), "authors".into(), "format".into()];
        let id = add_book_full(&db, &new).unwrap().book_id;
        let prov = provenance(&db, &id);
        for field in ["subtitle", "authors", "format"] {
            assert_eq!(prov[field], ("user".into(), true), "{field}");
        }
        assert_eq!(prov["title"], ("open_library".into(), false));
    }

    #[test]
    fn work_authors_are_marked() {
        let db = db();
        let mut new = dune();
        new.authors_from_work = true;
        let out = add_book_full(&db, &new).unwrap();
        assert_eq!(
            provenance(&db, &out.book_id)["authors"].0,
            "open_library_work"
        );
    }

    #[test]
    fn rejects_invalid_input_before_writing() {
        let db = db();
        let cases = [
            NewBook::default(),
            NewBook {
                isbns: vec!["123".into()],
                ..dune()
            },
            NewBook {
                page_count: Some(0),
                ..dune()
            },
            NewBook {
                duration_minutes: Some(-5),
                ..dune()
            },
            NewBook {
                format: Some("scroll".into()),
                ..dune()
            },
            NewBook {
                status: Some("on-hold".into()),
                ..dune()
            },
            NewBook {
                user_edited: vec!["rating".into()],
                ..dune()
            },
            NewBook {
                openlibrary_edition_key: Some("/works/OL1W".into()),
                ..dune()
            },
        ];
        for new in cases {
            assert!(
                matches!(add_book_full(&db, &new), Err(DbError::InvalidInput(_))),
                "{new:?}"
            );
        }
        assert_eq!(count(&db, "SELECT COUNT(*) FROM books"), 0);
    }

    #[test]
    fn a_duplicate_in_either_isbn_form_returns_the_existing_book() {
        let db = db();
        let repo = BookRepository::new(&db);
        // A legacy book stored with only its ISBN-10.
        let legacy = Book::new("Dune (legacy)");
        repo.create_book(&legacy).unwrap();
        repo.add_isbn("0441172717", &legacy.id).unwrap();
        let out = add_book_full(&db, &dune()).unwrap();
        assert_eq!(
            out,
            AddOutcome {
                book_id: legacy.id,
                created: false
            }
        );

        // Only the ISBN-13 stored, looked up by the ISBN-10.
        let other = Book::new("Cabal");
        repo.create_book(&other).unwrap();
        repo.add_isbn("9780002235730", &other.id).unwrap();
        let new = NewBook {
            title: "Cabal".into(),
            isbns: vec!["0-00-223573-0".into()],
            ..NewBook::default()
        };
        assert_eq!(add_book_full(&db, &new).unwrap().book_id, other.id);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM books"), 2);

        let owned = find_owned_isbns(
            &db,
            &[
                "9780441172719".into(),
                "0002235730".into(),
                "bad".into(),
                "9791234567896".into(),
            ],
        )
        .unwrap();
        assert_eq!(owned.len(), 2);
        assert_eq!(owned["9780441172719"], legacy.id);
        assert_eq!(owned["0002235730"], other.id);
    }

    #[test]
    fn a_979_isbn_has_no_isbn10_form() {
        let db = db();
        let new = NewBook {
            title: "Le livre".into(),
            isbns: vec!["9791034730193".into()],
            ..NewBook::default()
        };
        let out = add_book_full(&db, &new).unwrap();
        assert_eq!(
            book_detail(&db, &out.book_id).unwrap().isbns,
            ["9791034730193"]
        );
        assert!(!add_book_full(&db, &new).unwrap().created);
    }

    #[test]
    fn isbns_of_a_deleted_book_move_to_the_new_book() {
        let db = db();
        let first = add_book_full(&db, &dune()).unwrap().book_id;
        BookRepository::new(&db).delete_book(&first).unwrap();
        assert!(
            find_owned_isbns(&db, &["9780441172719".into()])
                .unwrap()
                .is_empty()
        );

        let second = add_book_full(&db, &dune()).unwrap();
        assert!(second.created);
        assert_ne!(second.book_id, first);
        assert_eq!(
            book_detail(&db, &second.book_id).unwrap().isbns,
            ["0441172717", "9780441172719"]
        );
        assert_eq!(count(&db, "SELECT COUNT(*) FROM isbns"), 2);
    }

    #[test]
    fn an_isbn_whose_forms_belong_to_different_books_is_not_owned_and_cannot_be_added() {
        let db = db();
        let repo = BookRepository::new(&db);
        for (title, isbn) in [("A", "9780441172719"), ("B", "0441172717")] {
            let b = Book::new(title);
            repo.create_book(&b).unwrap();
            repo.add_isbn(isbn, &b.id).unwrap();
        }
        assert!(
            find_owned_isbns(&db, &["0441172717".into()])
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            add_book_full(&db, &dune()),
            Err(DbError::InvalidInput(_))
        ));
    }

    #[test]
    fn isbns_split_across_books_are_rejected() {
        let db = db();
        let repo = BookRepository::new(&db);
        for (title, isbn) in [("A", "9780441172719"), ("B", "9780002235730")] {
            let b = Book::new(title);
            repo.create_book(&b).unwrap();
            repo.add_isbn(isbn, &b.id).unwrap();
        }
        let new = NewBook {
            isbns: vec!["9780441172719".into(), "9780002235730".into()],
            ..dune()
        };
        assert!(matches!(
            add_book_full(&db, &new),
            Err(DbError::InvalidInput(_))
        ));
    }

    #[test]
    fn the_initial_status_is_recorded_and_reading_opens_a_session() {
        let db = db();
        for (status, sessions) in [("reading", 1), ("read", 0), ("want-to-read", 0)] {
            let new = NewBook {
                title: status.into(),
                status: Some(status.into()),
                ..NewBook::default()
            };
            let id = add_book_full(&db, &new).unwrap().book_id;
            let detail = book_detail(&db, &id).unwrap();
            assert_eq!(detail.book.status, status);
            assert_eq!(detail.sessions.len(), sessions, "{status}");
            assert!(detail.sessions.iter().all(|s| s.finished_at.is_none()));
        }
    }

    #[test]
    fn a_late_failure_rolls_everything_back() {
        let db = db();
        SyncRepository::new(&db)
            .get_or_create_device("test")
            .unwrap();
        db.conn
            .execute_batch(
                "CREATE TRIGGER fail_late BEFORE INSERT ON metadata_provenance
                 WHEN NEW.field_name = 'openlibrary_work'
                 BEGIN SELECT RAISE(ABORT, 'forced'); END;",
            )
            .unwrap();
        let mut new = dune();
        new.status = Some("reading".into());
        assert!(add_book_full(&db, &new).is_err());
        for table in [
            "books",
            "isbns",
            "book_authors",
            "reading_sessions",
            "metadata_provenance",
            "sync_ops",
        ] {
            assert_eq!(
                count(&db, &format!("SELECT COUNT(*) FROM {table}")),
                0,
                "{table}"
            );
        }
    }

    #[test]
    fn an_enrolled_library_records_the_real_source() {
        let db = db();
        SyncRepository::new(&db)
            .get_or_create_device("test")
            .unwrap();
        let id = add_book_full(&db, &dune()).unwrap().book_id;
        let prov = provenance(&db, &id);
        assert_eq!(prov["title"].0, "open_library");
        assert_eq!(prov["page_count"].0, "open_library");
        // Fields the add doesn't describe keep the Create op's row.
        assert_eq!(prov["status"].0, "sync");
        let hlc: Option<String> = db
            .conn
            .query_row(
                "SELECT sync_hlc FROM metadata_provenance WHERE book_id = ?1 AND field_name = 'title'",
                [id.to_string()],
                |r| r.get(0),
            )
            .unwrap();
        assert!(hlc.is_some(), "the sync clock is kept");
        assert_eq!(
            count(
                &db,
                "SELECT COUNT(*) FROM sync_ops WHERE entity_type = 'book'"
            ),
            1
        );
    }
}
