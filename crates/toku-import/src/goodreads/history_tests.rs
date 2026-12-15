//! Tests for the reading history a Goodreads import keeps (#293,
//! `specs/001-lossless-goodreads-import`): read dates, date added, publisher, read count, review,
//! and private notes, on new books and, fill-only, on books already in the library.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use toku_core::{EntityType, OpType, ReadingSession, ReadingStatus};
use toku_db::{BookRepository, Database, ReadingTracker, SyncRepository};
use uuid::Uuid;

use crate::common::goodreads_child_id;
use crate::{GoodreadsImportOptions, ImportReport, import_goodreads};

/// One row of a full Goodreads export; empty strings are empty cells.
#[derive(Clone, Copy, Default)]
pub(super) struct Row<'a> {
    pub id: &'a str,
    pub title: &'a str,
    pub isbn13: &'a str,
    pub rating: &'a str,
    pub publisher: &'a str,
    pub date_read: &'a str,
    pub date_added: &'a str,
    pub shelves: &'a str,
    pub shelf: &'a str,
    pub review: &'a str,
    pub spoiler: &'a str,
    pub notes: &'a str,
    pub read_count: &'a str,
}

pub(super) fn row<'a>(id: &'a str, title: &'a str) -> Row<'a> {
    Row {
        id,
        title,
        shelf: "read",
        ..Row::default()
    }
}

pub(super) fn write_rows(dir: &Path, name: &str, rows: &[Row<'_>]) -> PathBuf {
    let path = dir.join(name);
    let mut w = csv::Writer::from_path(&path).unwrap();
    w.write_record([
        "Book Id",
        "Title",
        "Author",
        "Author l-f",
        "Additional Authors",
        "ISBN",
        "ISBN13",
        "My Rating",
        "Average Rating",
        "Publisher",
        "Binding",
        "Number of Pages",
        "Year Published",
        "Original Publication Year",
        "Date Read",
        "Date Added",
        "Bookshelves",
        "Bookshelves with positions",
        "Exclusive Shelf",
        "My Review",
        "Spoiler",
        "Private Notes",
        "Read Count",
        "Owned Copies",
    ])
    .unwrap();
    for r in rows {
        let isbn13 = if r.isbn13.is_empty() {
            String::new()
        } else {
            format!("=\"{}\"", r.isbn13)
        };
        w.write_record([
            r.id,
            r.title,
            "Some Author",
            "Author, Some",
            "",
            "",
            &isbn13,
            if r.rating.is_empty() { "0" } else { r.rating },
            "4.0",
            r.publisher,
            "Paperback",
            "300",
            "2001",
            "2000",
            r.date_read,
            r.date_added,
            r.shelves,
            "",
            r.shelf,
            r.review,
            r.spoiler,
            r.notes,
            r.read_count,
            "0",
        ])
        .unwrap();
    }
    w.flush().unwrap();
    path
}

pub(super) fn device_db() -> Database {
    let db = Database::open_in_memory().unwrap();
    SyncRepository::new(&db)
        .get_or_create_device("test-device")
        .unwrap();
    db
}

pub(super) fn import(db: &Database, csv: &Path) -> ImportReport {
    import_goodreads(db, csv, &GoodreadsImportOptions { dry_run: false }, None).unwrap()
}

pub(super) fn preview(db: &Database, csv: &Path) -> ImportReport {
    import_goodreads(db, csv, &GoodreadsImportOptions { dry_run: true }, None).unwrap()
}

pub(super) fn book_id(db: &Database, goodreads_id: &str) -> Uuid {
    let id: String = db
        .conn
        .query_row(
            "SELECT id FROM books WHERE goodreads_id = ?1",
            [goodreads_id],
            |r| r.get(0),
        )
        .unwrap();
    Uuid::parse_str(&id).unwrap()
}

pub(super) fn sessions(db: &Database, book: &Uuid) -> Vec<ReadingSession> {
    let mut all = BookRepository::new(db)
        .list_sessions_for_books(&[book.to_string()])
        .unwrap();
    all.sort_by_key(|s| s.finished_at);
    all
}

pub(super) fn noon(date: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(&format!("{date}T12:00:00Z"))
        .unwrap()
        .with_timezone(&Utc)
}

pub(super) fn ops_of(db: &Database, entity: EntityType) -> Vec<(OpType, serde_json::Value)> {
    SyncRepository::new(db)
        .get_unpushed_ops()
        .unwrap()
        .into_iter()
        .filter(|o| o.entity_type == entity)
        .map(|o| (o.op_type, o.fields.unwrap_or_default()))
        .collect()
}

// ── US1: read dates ──────────────────────────────────────────────────────────────────────────

#[test]
fn date_read_becomes_a_finished_read_at_noon_utc_without_start() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[
            Row {
                date_read: "2024/03/15",
                ..row("1", "Dune")
            },
            Row {
                date_read: "2024/06/01",
                shelf: "currently-reading",
                ..row("2", "Project Hail Mary")
            },
            Row {
                read_count: "1",
                ..row("3", "The Art of War")
            },
            Row {
                date_read: "2024-03-15",
                ..row("4", "Odd Shape")
            },
            Row {
                date_read: "2999/01/01",
                ..row("5", "From the Future")
            },
            Row {
                date_read: "2024/01/01",
                read_count: "0",
                shelf: "to-read",
                ..row("6", "Read Count Zero")
            },
        ],
    );
    let db = device_db();
    let report = import(&db, &csv);
    assert_eq!(report.imported, 6);

    let dune = book_id(&db, "1");
    let s = sessions(&db, &dune);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].started_at, None);
    assert_eq!(s[0].finished_at, Some(noon("2024-03-15")));
    assert_eq!(s[0].created_at, noon("2024-03-15"));
    assert_eq!(
        s[0].id,
        goodreads_child_id(&dune, "read", Some("2024-03-15"))
    );

    // A past read of a book on another shelf: the shelf still sets the status, and no reading
    // attempt is opened.
    let phm = book_id(&db, "2");
    assert_eq!(sessions(&db, &phm).len(), 1);
    let book = BookRepository::new(&db).get_book(&phm).unwrap();
    assert_eq!(book.status, ReadingStatus::Reading);
    let attempt = ReadingTracker::new(&db).current_attempt(&phm).unwrap();
    assert!(attempt.is_some_and(|a| a.finished_at.is_some()));

    // Read without a date: an undated read, as before.
    let aow = book_id(&db, "3");
    assert!(sessions(&db, &aow).is_empty());
    assert_eq!(
        BookRepository::new(&db).get_book(&aow).unwrap().status,
        ReadingStatus::Read
    );

    // Unreadable and future dates are skipped and counted.
    assert!(sessions(&db, &book_id(&db, "4")).is_empty());
    assert!(sessions(&db, &book_id(&db, "5")).is_empty());
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w == "Date Read on 2 books couldn't be read"),
        "{:?}",
        report.warnings
    );
    assert!(
        !report.warnings.iter().any(|w| w.contains("isn't imported")),
        "{:?}",
        report.warnings
    );

    // Read Count 0 doesn't outweigh a date.
    assert_eq!(sessions(&db, &book_id(&db, "6")).len(), 1);

    // Each read syncs, with the start sent as the finish plus the flag (ADR-018).
    let session_ops = ops_of(&db, EntityType::Session);
    assert_eq!(session_ops.len(), 3, "{session_ops:?}");
    for (op, fields) in &session_ops {
        assert_eq!(*op, OpType::Create);
        assert_eq!(fields["start_unknown"], true);
        assert_eq!(fields["started_at"], fields["finished_at"]);
    }
}

// ── US2: re-import fills in what an earlier import left behind ───────────────────────────────

/// What a reader sees of the library, plus the sync log size, for "nothing changed" checks.
pub(super) fn snapshot(db: &Database) -> (Vec<String>, i64) {
    let mut out = Vec::new();
    for sql in [
        "SELECT id || ' ' || title || ' ' || created_at || ' ' || COALESCE(publisher, '-') || ' '
            || COALESCE(read_count, '-') || ' ' || COALESCE(deleted_at, '-') FROM books ORDER BY id",
        "SELECT id || ' ' || book_id || ' ' || COALESCE(started_at, '-') || ' '
            || COALESCE(finished_at, '-') FROM reading_sessions ORDER BY id",
        "SELECT book_id || ' ' || field_name || ' ' || source FROM metadata_provenance
            ORDER BY book_id, field_name",
        "SELECT bt.book_id || ' ' || t.name FROM book_tags bt JOIN tags t ON t.id = bt.tag_id
            ORDER BY 1",
    ] {
        let mut stmt = db.conn.prepare(sql).unwrap();
        out.extend(
            stmt.query_map([], |r| r.get::<_, String>(0))
                .unwrap()
                .map(Result::unwrap),
        );
    }
    let ops: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM sync_ops", [], |r| r.get(0))
        .unwrap();
    (out, ops)
}

/// The same rows as an earlier build would have imported them (no read dates kept), and as
/// the export now carries them.
fn earlier_and_now(dir: &Path) -> (PathBuf, PathBuf) {
    let now = [
        Row {
            date_read: "2024/03/15",
            shelves: "sci-fi, classics",
            ..row("1", "Dune")
        },
        Row {
            date_read: "2023/12/25",
            isbn13: "9780060853983",
            ..row("2", "Good Omens")
        },
    ];
    let earlier: Vec<Row<'_>> = now
        .iter()
        .map(|r| Row {
            date_read: "",
            ..*r
        })
        .collect();
    (
        write_rows(dir, "earlier.csv", &earlier),
        write_rows(dir, "now.csv", &now),
    )
}

#[test]
fn reimport_fills_only_what_is_missing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (_, now) = earlier_and_now(tmp.path());
    let db = device_db();
    // Dune came from an earlier Goodreads import; Good Omens was added by hand (by ISBN).
    let only_dune = write_rows(
        tmp.path(),
        "dune.csv",
        &[Row {
            shelves: "sci-fi, classics",
            ..row("1", "Dune")
        }],
    );
    import(&db, &only_dune);
    let mut omens = toku_core::Book::new("Good Omens");
    omens.status = ReadingStatus::Read;
    let repo = BookRepository::new(&db);
    repo.create_book(&omens).unwrap();
    repo.add_isbn("9780060853983", &omens.id).unwrap();

    let report = import(&db, &now);
    assert_eq!(
        (
            report.imported,
            report.updated,
            report.skipped,
            report.linked
        ),
        (0, 2, 0, 1)
    );
    let titles: Vec<&str> = report
        .updated_samples
        .iter()
        .map(|s| s.title.as_str())
        .collect();
    assert_eq!(titles, ["Dune", "Good Omens"]);
    let dune = book_id(&db, "1");
    assert_eq!(
        sessions(&db, &dune)
            .iter()
            .map(|s| s.finished_at)
            .collect::<Vec<_>>(),
        [Some(noon("2024-03-15"))]
    );
    assert_eq!(
        sessions(&db, &omens.id)
            .iter()
            .map(|s| s.finished_at)
            .collect::<Vec<_>>(),
        [Some(noon("2023-12-25"))]
    );
}

#[test]
fn reimport_keeps_user_edits_and_same_day_reads() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (earlier, now) = earlier_and_now(tmp.path());
    let db = device_db();
    import(&db, &earlier);
    let dune = book_id(&db, "1");
    let omens = book_id(&db, "2");

    // The reader renamed Dune and removed one of its tags, and logged Good Omens' read in toku
    // on the same day Goodreads has (a different time of day).
    toku_db::edit_book(
        &db,
        &dune,
        &toku_db::BookEditRequest {
            edit: toku_db::BookEdit {
                title: Some("Dune (1965)".into()),
                ..Default::default()
            },
            expected: toku_db::BookEdit {
                title: Some("Dune".into()),
                ..Default::default()
            },
            remove_tags: vec!["classics".into()],
            ..Default::default()
        },
    )
    .unwrap();
    let mut logged = ReadingSession::new(omens);
    logged.finished_at = Some(noon("2023-12-25") + chrono::Duration::hours(9));
    BookRepository::new(&db)
        .create_reading_session(&logged)
        .unwrap();

    let report = import(&db, &now);
    assert_eq!((report.updated, report.skipped), (1, 1));
    let book = BookRepository::new(&db).get_book(&dune).unwrap();
    assert_eq!(book.title, "Dune (1965)");
    let tags: Vec<String> = BookRepository::new(&db)
        .get_book_tags(&dune)
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect();
    assert_eq!(tags, ["sci-fi"]);
    assert_eq!(sessions(&db, &dune).len(), 1);
    assert_eq!(
        sessions(&db, &omens).len(),
        1,
        "a read on the same UTC day isn't added again"
    );
}

#[test]
fn soft_deleted_books_are_not_backfilled() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (earlier, now) = earlier_and_now(tmp.path());
    let db = device_db();
    import(&db, &earlier);
    let dune = book_id(&db, "1");
    assert!(BookRepository::new(&db).delete_book(&dune).unwrap());

    let report = import(&db, &now);
    assert_eq!((report.imported, report.updated), (0, 1));
    assert!(sessions(&db, &dune).is_empty());
}

#[test]
fn third_import_changes_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (earlier, now) = earlier_and_now(tmp.path());
    let db = device_db();
    import(&db, &earlier);
    let second = import(&db, &now);
    assert_eq!(second.updated, 2);

    let before = snapshot(&db);
    let third = import(&db, &now);
    assert_eq!((third.imported, third.updated, third.skipped), (0, 0, 2));
    assert_eq!(snapshot(&db), before);
}

#[test]
fn updated_counts_existing_books_that_gained_items() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (earlier, _) = earlier_and_now(tmp.path());
    let db = device_db();
    import(&db, &earlier);
    // Only Dune has something new: Good Omens' date is already there.
    let partly = write_rows(
        tmp.path(),
        "partly.csv",
        &[
            Row {
                date_read: "2024/03/15",
                ..row("1", "Dune")
            },
            row("2", "Good Omens"),
        ],
    );
    let report = import(&db, &partly);
    assert_eq!((report.updated, report.skipped), (1, 1));
    assert_eq!(report.updated_samples[0].title, "Dune");
}

/// A preview of a fill reports exactly what the commit then does, and writes nothing (FR-009).
#[test]
fn preview_of_a_fill_matches_its_commit() {
    let tmp = tempfile::TempDir::new().unwrap();
    let (earlier, now) = earlier_and_now(tmp.path());
    let db = device_db();
    import(&db, &earlier);
    let before = snapshot(&db);

    let p = preview(&db, &now);
    assert_eq!(snapshot(&db), before, "a preview writes nothing");
    let c = import(&db, &now);
    let counts = |r: &ImportReport| (r.imported, r.updated, r.skipped, r.linked, r.errors);
    assert_eq!(counts(&p), counts(&c));
    assert_eq!(p.warnings, c.warnings);
    let titles = |r: &ImportReport| -> Vec<String> {
        r.updated_samples.iter().map(|s| s.title.clone()).collect()
    };
    assert_eq!(titles(&p), titles(&c));
}

// ── US3: reviews and private notes ───────────────────────────────────────────────────────────

/// `(id, content, rating, deleted)` of a table's rows for a book.
fn texts(db: &Database, table: &str, book: &Uuid) -> Vec<(String, String, Option<i64>, bool)> {
    let rating = if table == "reviews" { "rating" } else { "NULL" };
    let mut stmt = db
        .conn
        .prepare(&format!(
            "SELECT id, content, {rating}, deleted_at IS NOT NULL FROM {table}
             WHERE book_id = ?1 ORDER BY id"
        ))
        .unwrap();
    stmt.query_map([book.to_string()], |r| {
        Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
    })
    .unwrap()
    .map(Result::unwrap)
    .collect()
}

#[test]
fn review_is_stored_once_without_spoiler() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[
            Row {
                review: "Line one<br/>Line two &amp; <i>more</i>",
                spoiler: "true",
                rating: "5",
                ..row("1", "Dune")
            },
            Row {
                review: "A second review of the same book",
                ..row("1", "Dune")
            },
        ],
    );
    let db = device_db();
    let report = import(&db, &csv);
    let dune = book_id(&db, "1");
    let review_id = goodreads_child_id(&dune, "review", None).to_string();
    assert_eq!(
        texts(&db, "reviews", &dune),
        [(
            review_id,
            "Line one\nLine two & more".to_string(),
            None,
            false
        )]
    );
    assert_eq!(
        BookRepository::new(&db).get_book(&dune).unwrap().rating,
        Some(10),
        "the rating stays on the book"
    );
    assert_eq!(
        report.updated, 0,
        "one review per book: the second isn't added"
    );
    assert!(
        !report
            .warnings
            .iter()
            .any(|w| w.contains("Spoiler") || w.contains("Review")),
        "{:?}",
        report.warnings
    );
    let ops = ops_of(&db, EntityType::Review);
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].1["content"], "Line one\nLine two & more");
}

#[test]
fn private_notes_become_a_book_note() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[Row {
            notes: "  Reread before the film.\nBorrowed from Ana.  ",
            ..row("1", "Dune")
        }],
    );
    let db = device_db();
    let report = import(&db, &csv);
    let dune = book_id(&db, "1");
    let note_id = goodreads_child_id(&dune, "note", None).to_string();
    assert_eq!(
        texts(&db, "notes", &dune),
        [(
            note_id,
            "Reread before the film.\nBorrowed from Ana.".to_string(),
            None,
            false
        )]
    );
    assert!(
        !report.warnings.iter().any(|w| w.contains("Private Notes")),
        "{:?}",
        report.warnings
    );
    assert_eq!(ops_of(&db, EntityType::Note).len(), 1);
}

#[test]
fn reviews_and_notes_never_appear_in_report_or_warnings() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[
            Row {
                review: "SECRET-REVIEW-TEXT",
                notes: "SECRET-NOTE-TEXT",
                date_read: "2024-99-99",
                ..row("1", "Dune")
            },
            Row {
                review: "SECRET-REVIEW-TEXT",
                notes: "SECRET-NOTE-TEXT",
                ..row("1", "Dune")
            },
        ],
    );
    let db = device_db();
    for report in [preview(&db, &csv), import(&db, &csv)] {
        let json = serde_json::to_string(&report).unwrap();
        assert!(!json.contains("SECRET"), "{json}");
        assert!(!report.to_string().contains("SECRET"));
    }
}

#[test]
fn whitespace_only_notes_and_empty_reviews_store_nothing() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[Row {
            review: "<br/><br />",
            notes: " \t ",
            ..row("1", "Dune")
        }],
    );
    let db = device_db();
    import(&db, &csv);
    let dune = book_id(&db, "1");
    assert!(texts(&db, "reviews", &dune).is_empty());
    assert!(texts(&db, "notes", &dune).is_empty());
}

#[test]
fn long_reviews_and_notes_are_stored_in_full() {
    let tmp = tempfile::TempDir::new().unwrap();
    let long = "word ".repeat(20_000);
    let long = long.trim();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[Row {
            review: long,
            notes: long,
            ..row("1", "Dune")
        }],
    );
    let db = device_db();
    import(&db, &csv);
    let dune = book_id(&db, "1");
    assert_eq!(texts(&db, "reviews", &dune)[0].1.len(), long.len());
    assert_eq!(texts(&db, "notes", &dune)[0].1.len(), long.len());
}

#[test]
fn reimport_adds_missing_review_and_note_but_never_one_the_reader_changed() {
    let tmp = tempfile::TempDir::new().unwrap();
    let bare = write_rows(
        tmp.path(),
        "bare.csv",
        &[row("1", "Dune"), row("2", "Emma")],
    );
    let full = write_rows(
        tmp.path(),
        "full.csv",
        &[
            Row {
                review: "Amazing.",
                notes: "Reread soon.",
                ..row("1", "Dune")
            },
            Row {
                review: "Witty.",
                notes: "Gift from Ana.",
                ..row("2", "Emma")
            },
        ],
    );
    let db = device_db();
    import(&db, &bare);
    let filled = import(&db, &full);
    assert_eq!(filled.updated, 2);
    let (dune, emma) = (book_id(&db, "1"), book_id(&db, "2"));
    assert_eq!(texts(&db, "reviews", &dune).len(), 1);
    assert_eq!(texts(&db, "notes", &emma).len(), 1);

    // The reader deletes Dune's review and rewrites Emma's note in toku.
    db.conn
        .execute(
            "UPDATE reviews SET deleted_at = '2026-01-01T00:00:00+00:00' WHERE book_id = ?1",
            [dune.to_string()],
        )
        .unwrap();
    db.conn
        .execute(
            "UPDATE notes SET content = 'Mine now.' WHERE book_id = ?1",
            [emma.to_string()],
        )
        .unwrap();
    let before = snapshot(&db);
    let again = import(&db, &full);
    assert_eq!((again.updated, again.skipped), (0, 2));
    assert_eq!(snapshot(&db), before);
    let dune_reviews = texts(&db, "reviews", &dune);
    assert!(
        dune_reviews.len() == 1 && dune_reviews[0].3,
        "stays deleted"
    );
    assert_eq!(texts(&db, "notes", &emma)[0].1, "Mine now.");
}

// ── US4: publisher, read count, date added ───────────────────────────────────────────────────

fn provenance(db: &Database, book: &Uuid, field: &str) -> Option<String> {
    db.conn
        .query_row(
            "SELECT source FROM metadata_provenance WHERE book_id = ?1 AND field_name = ?2",
            [book.to_string(), field.to_string()],
            |r| r.get(0),
        )
        .ok()
}

#[test]
fn publisher_is_stored_with_provenance() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[
            Row {
                publisher: "  Ace  ",
                ..row("1", "Dune")
            },
            row("2", "No Publisher"),
        ],
    );
    let db = device_db();
    let report = import(&db, &csv);
    let (dune, other) = (book_id(&db, "1"), book_id(&db, "2"));
    let repo = BookRepository::new(&db);
    assert_eq!(
        repo.get_book(&dune).unwrap().publisher.as_deref(),
        Some("Ace")
    );
    assert_eq!(
        provenance(&db, &dune, "publisher").as_deref(),
        Some("goodreads_import")
    );
    assert_eq!(repo.get_book(&other).unwrap().publisher, None);
    assert_eq!(provenance(&db, &other, "publisher"), None);
    assert!(
        !report.warnings.iter().any(|w| w.contains("Publisher")),
        "{:?}",
        report.warnings
    );
    let creates: Vec<_> = ops_of(&db, EntityType::Book)
        .into_iter()
        .filter(|(op, _)| *op == OpType::Create)
        .map(|(_, f)| f["publisher"].clone())
        .collect();
    assert!(creates.contains(&serde_json::json!("Ace")), "{creates:?}");
}

#[test]
fn read_count_is_stored_and_adds_no_undated_reads() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[
            Row {
                read_count: "3",
                date_read: "2024/04/10",
                ..row("1", "Reread")
            },
            Row {
                read_count: "1",
                ..row("2", "Once")
            },
            Row {
                read_count: "0",
                ..row("3", "Never")
            },
            Row {
                read_count: "many",
                ..row("4", "Unparsable")
            },
        ],
    );
    let db = device_db();
    let report = import(&db, &csv);
    let repo = BookRepository::new(&db);
    let count = |id: &str| repo.get_book(&book_id(&db, id)).unwrap().read_count;
    assert_eq!(
        [count("1"), count("2"), count("3"), count("4")],
        [Some(3), Some(1), None, None]
    );
    assert_eq!(
        provenance(&db, &book_id(&db, "1"), "read_count").as_deref(),
        Some("goodreads_import")
    );
    assert_eq!(
        sessions(&db, &book_id(&db, "1")).len(),
        1,
        "only the dated read"
    );
    assert!(sessions(&db, &book_id(&db, "2")).is_empty());
    assert!(
        !report.warnings.iter().any(|w| w.contains("Read Count")),
        "{:?}",
        report.warnings
    );
}

#[test]
fn date_added_sets_created_at_and_sort_order() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_rows(
        tmp.path(),
        "export.csv",
        &[
            Row {
                date_added: "2022/06/15",
                ..row("1", "Older")
            },
            Row {
                date_added: "2024/02/20",
                ..row("2", "Newer")
            },
            row("3", "No Date Added"),
            Row {
                date_added: "2024-02-20",
                ..row("4", "Odd Date Added")
            },
        ],
    );
    let db = device_db();
    let started = Utc::now();
    let report = import(&db, &csv);
    let repo = BookRepository::new(&db);
    let added = |id: &str| repo.get_book(&book_id(&db, id)).unwrap().created_at;
    assert_eq!(added("1"), noon("2022-06-15"));
    assert_eq!(added("2"), noon("2024-02-20"));
    assert!(
        added("3") >= started && added("4") >= started,
        "the import time, as before"
    );
    assert_eq!(
        provenance(&db, &book_id(&db, "1"), "created_at").as_deref(),
        Some("goodreads_import")
    );
    assert_eq!(provenance(&db, &book_id(&db, "3"), "created_at"), None);
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w == "Date Added on 1 book couldn't be read"),
        "{:?}",
        report.warnings
    );
    assert!(
        !report.warnings.iter().any(|w| w.contains("isn't imported")),
        "{:?}",
        report.warnings
    );
}

#[test]
fn reimport_fills_book_fields_without_overriding_the_reader() {
    let tmp = tempfile::TempDir::new().unwrap();
    let bare = write_rows(
        tmp.path(),
        "bare.csv",
        &[row("1", "Dune"), row("2", "Emma"), row("3", "Later Added")],
    );
    let db = device_db();
    import(&db, &bare);
    let (dune, emma, later) = (book_id(&db, "1"), book_id(&db, "2"), book_id(&db, "3"));
    // A book added by hand, recognized by ISBN: its date added is the reader's, not Goodreads'.
    let mut by_hand = toku_core::Book::new("By Hand");
    by_hand.created_at = noon("2025-01-01");
    BookRepository::new(&db).create_book(&by_hand).unwrap();
    BookRepository::new(&db)
        .add_isbn("9780441172719", &by_hand.id)
        .unwrap();
    // The reader cleared Emma's publisher (a user edit with no value).
    db.conn
        .execute(
            "INSERT INTO metadata_provenance (book_id, field_name, source, source_date,
                 is_user_override)
             VALUES (?1, 'publisher', 'user', '2026-01-01T00:00:00+00:00', 1)",
            [emma.to_string()],
        )
        .unwrap();
    let dune_added = BookRepository::new(&db).get_book(&dune).unwrap().created_at;

    let full = write_rows(
        tmp.path(),
        "full.csv",
        &[
            Row {
                publisher: "Ace",
                read_count: "2",
                date_added: "2022/06/15",
                ..row("1", "Dune")
            },
            Row {
                publisher: "Penguin",
                ..row("2", "Emma")
            },
            Row {
                date_added: "2999/01/01",
                ..row("3", "Later Added")
            },
            Row {
                date_added: "2020/01/01",
                isbn13: "9780441172719",
                ..row("4", "By Hand")
            },
        ],
    );
    let report = import(&db, &full);
    assert_eq!((report.updated, report.skipped), (1, 3), "{report:?}");
    let repo = BookRepository::new(&db);
    let d = repo.get_book(&dune).unwrap();
    assert_eq!(
        (d.publisher.as_deref(), d.read_count),
        (Some("Ace"), Some(2))
    );
    assert_eq!(d.created_at, noon("2022-06-15"));
    assert!(d.created_at < dune_added);
    assert_eq!(
        repo.get_book(&emma).unwrap().publisher,
        None,
        "cleared stays cleared"
    );
    assert!(repo.get_book(&later).unwrap().created_at < noon("2999-01-01"));
    assert_eq!(
        repo.get_book(&by_hand.id).unwrap().created_at,
        noon("2025-01-01")
    );

    // One Book Update with the filled fields, after the import's other ops.
    let updates: Vec<_> = ops_of(&db, EntityType::Book)
        .into_iter()
        .filter(|(op, _)| *op == OpType::Update)
        .map(|(_, f)| f)
        .collect();
    assert_eq!(updates.len(), 1, "{updates:?}");
    assert_eq!(updates[0]["publisher"], "Ace");
    assert_eq!(updates[0]["read_count"], 2);
    assert_eq!(updates[0]["created_at"], noon("2022-06-15").to_rfc3339());

    let before = snapshot(&db);
    assert_eq!(import(&db, &full).updated, 0);
    assert_eq!(snapshot(&db), before);
}

// ── SC-001: every column of the fixture ──────────────────────────────────────────────────────

#[test]
fn fixture_round_trips_every_column() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/goodreads/export.csv");
    let db = device_db();
    let started = Utc::now();
    let report = import(&db, &fixture);
    assert_eq!((report.imported, report.errors), (8, 0));
    assert_eq!(report.warnings, ["Date Added on 1 book couldn't be read"]);

    let repo = BookRepository::new(&db);
    let one = |sql: &str, id: &Uuid| -> Option<String> {
        db.conn.query_row(sql, [id.to_string()], |r| r.get(0)).ok()
    };
    // (Goodreads id, read day, publisher, read count, date added, review, note)
    type Expected<'a> = (
        &'a str,
        Option<&'a str>,
        Option<&'a str>,
        Option<i32>,
        Option<&'a str>,
        Option<&'a str>,
        Option<&'a str>,
    );
    let expected: [Expected<'_>; 8] = [
        (
            "3",
            Some("2024-03-15"),
            Some("Ace"),
            Some(1),
            Some("2023-01-10"),
            Some("Amazing book about desert planets"),
            Some("Reread before the film."),
        ),
        ("6", None, Some("Ace"), None, None, None, None),
        (
            "100",
            Some("2024-06-01"),
            Some("Ballantine Books"),
            None,
            Some("2024-05-01"),
            None,
            None,
        ),
        (
            "42",
            Some("2023-12-25"),
            Some("William Morrow"),
            Some(2),
            Some("2022-06-15"),
            Some("Brilliant collaboration — \"pure joy\" from start to finish!"),
            None,
        ),
        // One column short (a malformed export row): values shift left by one, so its Private
        // Notes cell holds the Read Count's "0". The importer keeps what the column holds.
        ("999", Some("2024-01-01"), None, None, None, None, Some("0")),
        (
            "55",
            None,
            Some("Shambhala"),
            Some(1),
            Some("2024-03-01"),
            None,
            None,
        ),
        (
            "77",
            Some("2024-04-10"),
            Some("NYU Press"),
            Some(3),
            Some("2024-01-15"),
            Some("Excellent overview of Gödel's incompleteness theorems.\n\nShort & clear."),
            None,
        ),
        (
            "200",
            Some("2024-08-01"),
            Some("Penguin Press"),
            Some(1),
            Some("2024-07-01"),
            None,
            None,
        ),
    ];
    for (gr, read, publisher, read_count, added, review, note) in expected {
        let id = book_id(&db, gr);
        let book = repo.get_book(&id).unwrap();
        let reads: Vec<_> = sessions(&db, &id)
            .iter()
            .map(|s| (s.started_at, s.finished_at))
            .collect();
        assert_eq!(
            reads,
            read.map(|d| (None, Some(noon(d))))
                .into_iter()
                .collect::<Vec<_>>(),
            "{gr}"
        );
        assert_eq!(book.publisher.as_deref(), publisher, "{gr}");
        assert_eq!(book.read_count, read_count, "{gr}");
        match added {
            Some(d) => assert_eq!(book.created_at, noon(d), "{gr}"),
            None => assert!(book.created_at >= started, "{gr}: the import time"),
        }
        assert_eq!(
            one("SELECT content FROM reviews WHERE book_id = ?1", &id).as_deref(),
            review,
            "{gr}"
        );
        assert_eq!(
            one("SELECT content FROM notes WHERE book_id = ?1", &id).as_deref(),
            note,
            "{gr}"
        );
    }
    // The Spoiler flag (Dune's is set) is dropped without a trace (D6).
    let spoiler: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM sync_ops WHERE fields_json LIKE '%poiler%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(spoiler, 0);
}
