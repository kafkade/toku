//! Importing a Goodreads export on one device syncs the books with their authors, ISBNs, tags,
//! and Goodreads ids (#286), so importing the same file on another device recognizes them and
//! leaves edits made since (a removed tag) alone.

use std::io::Write;
use std::path::{Path, PathBuf};

use toku_core::SyncOp;
use toku_db::{BookRepository, Database, SyncRepository};
use toku_import::{GoodreadsImportOptions, import_goodreads};

fn device(name: &str) -> Database {
    let db = Database::open_in_memory().unwrap();
    SyncRepository::new(&db).get_or_create_device(name).unwrap();
    db
}

/// Every op `from` hasn't pushed yet, applied on `to`.
fn send(from: &Database, to: &Database) -> Vec<SyncOp> {
    let sync = SyncRepository::new(from);
    let ops = sync.get_unpushed_ops().unwrap();
    let ids: Vec<_> = ops.iter().map(|o| o.op_id).collect();
    sync.mark_ops_pushed(&ids).unwrap();
    for op in ops.iter().rev() {
        SyncRepository::new(to).apply_remote_op(op).unwrap();
    }
    ops
}

fn rows(db: &Database, sql: &str) -> Vec<String> {
    let mut stmt = db.conn.prepare(sql).unwrap();
    stmt.query_map([], |r| {
        Ok(format!(
            "{} | {}",
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?.unwrap_or_default()
        ))
    })
    .unwrap()
    .collect::<Result<_, _>>()
    .unwrap()
}

/// The imported library as the user sees it: books, authors, ISBNs, tags, Goodreads ids.
fn library(db: &Database) -> Vec<String> {
    [
        "SELECT id, title FROM books ORDER BY id",
        "SELECT ba.book_id || ' ' || ba.role || ' ' || ba.position, a.name FROM book_authors ba
         JOIN authors a ON a.id = ba.author_id ORDER BY 1, 2",
        "SELECT isbn, book_id FROM isbns ORDER BY isbn",
        "SELECT bt.book_id, t.name FROM book_tags bt JOIN tags t ON t.id = bt.tag_id ORDER BY 1, 2",
        "SELECT id, goodreads_id FROM books ORDER BY id",
        "SELECT id, search_text FROM books ORDER BY id",
    ]
    .iter()
    .flat_map(|sql| rows(db, sql))
    .collect()
}

fn write_csv(dir: &Path) -> PathBuf {
    let path = dir.join("goodreads_library_export.csv");
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(f, "Book Id,Title,Author,Author l-f,Additional Authors,ISBN,ISBN13,My Rating,Average Rating,Publisher,Binding,Number of Pages,Year Published,Original Publication Year,Date Read,Date Added,Bookshelves,Bookshelves with positions,Exclusive Shelf,My Review,Spoiler,Private Notes,Read Count,Owned Copies").unwrap();
    writeln!(f, r#"3,Dune,Frank Herbert,"Herbert, Frank",Brian Herbert,="0441172717",="9780441172719",5,4.25,Ace,Paperback,896,2005,1965,,2023/01/10,"sci-fi, classics",,read,,,,1,1"#).unwrap();
    // No ISBN: only its Goodreads id can recognize it on another device.
    writeln!(f, r#"77,The Left Hand of Darkness,Ursula K. Le Guin,"Le Guin, Ursula K.",,,,4,4.1,Ace,Paperback,304,1969,1969,,2023/02/01,classics,,to-read,,,,0,0"#).unwrap();
    path
}

fn import(db: &Database, csv: &Path) -> toku_import::ImportReport {
    import_goodreads(db, csv, &GoodreadsImportOptions { dry_run: false }, None).unwrap()
}

#[test]
fn an_import_syncs_books_with_their_authors_isbns_tags_and_goodreads_ids() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_csv(tmp.path());
    let a = device("a");
    let b = device("b");
    assert_eq!(import(&a, &csv).imported, 2);
    send(&a, &b);
    assert_eq!(library(&a), library(&b));
    assert_eq!(BookRepository::new(&b).list_books().unwrap().len(), 2);
}

#[test]
fn importing_the_file_again_on_another_device_keeps_a_removed_tag_removed() {
    let tmp = tempfile::TempDir::new().unwrap();
    let csv = write_csv(tmp.path());
    let a = device("a");
    let b = device("b");
    import(&a, &csv);
    let repo = BookRepository::new(&a);
    for book in repo.list_books().unwrap() {
        repo.remove_tag_from_book(&book.id, "classics").unwrap();
    }
    send(&a, &b);

    let again = import(&b, &csv);
    assert_eq!((again.imported, again.skipped), (0, 2));
    assert!(
        SyncRepository::new(&b)
            .get_unpushed_ops()
            .unwrap()
            .is_empty(),
        "recognized books aren't touched"
    );
    let tags = rows(
        &b,
        "SELECT bt.book_id, t.name FROM book_tags bt JOIN tags t ON t.id = bt.tag_id",
    );
    assert!(tags.iter().all(|t| !t.ends_with("classics")), "{tags:?}");
    assert_eq!(library(&a), library(&b));
}

fn write_history_csv(dir: &Path, name: &str, with_dates: bool) -> PathBuf {
    let path = dir.join(name);
    let mut f = std::fs::File::create(&path).unwrap();
    writeln!(
        f,
        "Book Id,Title,Author,ISBN13,My Rating,Date Read,Exclusive Shelf"
    )
    .unwrap();
    let (dune, omens) = if with_dates {
        ("2024/03/15", "2023/12/25")
    } else {
        ("", "")
    };
    writeln!(f, r#"3,Dune,Frank Herbert,="9780441172719",5,{dune},read"#).unwrap();
    writeln!(f, "42,Good Omens,Neil Gaiman,,5,{omens},read").unwrap();
    path
}

/// Reading sessions as the user sees them, with the start as stored (NULL when unknown).
fn reads(db: &Database) -> Vec<String> {
    rows(
        db,
        "SELECT id || ' ' || book_id || ' ' || COALESCE(finished_at, '-'), started_at
         FROM reading_sessions ORDER BY id",
    )
}

/// A re-import that fills in read dates for books already in the library (#293) reaches the
/// other device, which stores the unknown starts as unknown, whatever order the ops arrive in.
#[test]
fn backfilled_history_reaches_second_device() {
    let tmp = tempfile::TempDir::new().unwrap();
    let earlier = write_history_csv(tmp.path(), "earlier.csv", false);
    let now = write_history_csv(tmp.path(), "now.csv", true);
    let a = device("a");
    let b = device("b");
    import(&a, &earlier);
    send(&a, &b);

    let report = import(&a, &now);
    assert_eq!((report.imported, report.updated), (0, 2));
    send(&a, &b);

    let on_a = reads(&a);
    assert_eq!(on_a.len(), 2);
    assert!(
        on_a.iter().all(|r| r.ends_with(" | ")),
        "unknown starts: {on_a:?}"
    );
    assert_eq!(reads(&b), on_a);
    assert_eq!(library(&a), library(&b));

    // B importing the same file finds nothing missing.
    let again = import(&b, &now);
    assert_eq!((again.imported, again.updated, again.skipped), (0, 0, 2));
    assert!(
        SyncRepository::new(&b)
            .get_unpushed_ops()
            .unwrap()
            .is_empty()
    );
}

/// Everything the fixture's history adds, as stored (starts NULL when unknown).
fn history(db: &Database) -> Vec<String> {
    [
        "SELECT id || ' ' || COALESCE(publisher, '-') || ' ' || COALESCE(read_count, '-'),
                created_at FROM books ORDER BY id",
        "SELECT id || ' ' || book_id || ' ' || COALESCE(finished_at, '-'), started_at
         FROM reading_sessions ORDER BY id",
        "SELECT id || ' ' || book_id, content FROM reviews ORDER BY id",
        "SELECT id || ' ' || book_id, content FROM notes ORDER BY id",
    ]
    .iter()
    .flat_map(|sql| rows(db, sql))
    .collect()
}

/// The fixture's whole history — reads without starts, reviews, notes, publishers, read counts,
/// and dates added — reaches another device whatever order its ops arrive in, and arriving
/// twice changes nothing (#293, FR-014, SC-005).
#[test]
fn import_history_reaches_second_device() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/goodreads/export.csv");
    let a = device("a");
    let b = device("b");
    assert_eq!(import(&a, &fixture).imported, 8);
    let ops = send(&a, &b);
    for op in &ops {
        SyncRepository::new(&b).apply_remote_op(op).unwrap();
    }

    let on_a = history(&a);
    assert!(
        on_a.iter().any(|r| r.ends_with("Reread before the film.")),
        "{on_a:?}"
    );
    assert!(
        on_a.iter()
            .any(|r| r.contains("Gödel's incompleteness theorems.\n\nShort & clear."))
    );
    assert!(
        on_a.iter()
            .any(|r| r.contains(" Ace 1 | 2023-01-10T12:00:00+00:00")),
        "{on_a:?}"
    );
    assert_eq!(history(&b), on_a);
    assert_eq!(library(&a), library(&b));
}
