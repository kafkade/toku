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
