//! A deterministic demo library: the shared fixture for Rust tests, the apps' Swift tests, and
//! the UI tests (#268). It exercises every browse, filter, detail, and stats path.
//!
//! Dates are relative to `today` (UTC year `Y`). Expected numbers, for reference:
//! - 129 live books (more than one page of 100); "The Art of War" sorts onto page two by title.
//! - Marked read (status): Dune, Gödel's Proof, Imported Classic → 3 books, 1,325 pages.
//! - Finishes in `Y`: Dune twice (January and March) → 2 finishes, 1,792 pages; months
//!   January–March = 1, 0, 1. A deleted book's February finish never counts.
//! - Finishes all time: 3 (Dune twice, Gödel's Proof in `Y - 1`), 1,921 pages.
//! - Tags: "dark" as a general tag (Neuromancer) and as a mood tag (Dune); "sci-fi" (Dune).
//! - Shelves: regular "Favorites" (Dune, Neuromancer); smart "Long reads" (`pages:>400`:
//!   Dune, Project Hail Mary).

use std::path::Path;

use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc};
use toku_core::{
    Author, Book, BookFormat, ContributorRole, ProgressType, ReadingProgress, ReadingSession,
    ReadingStatus, SmartFilter, TagType,
};
use uuid::Uuid;

use crate::{BookRepository, Database, DbError};

/// Number of filler books ("Library Book 001" …).
pub const FILLER_BOOKS: usize = 122;

fn utc(y: i32, m: u32, d: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, m, d, 12, 0, 0)
        .single()
        .expect("valid fixture date")
}

struct Seed<'a> {
    title: &'a str,
    authors: &'a [&'a str],
    pages: Option<i32>,
    status: ReadingStatus,
    rating: Option<i32>,
    format: BookFormat,
}

fn add(repo: &BookRepository<'_>, seed: Seed<'_>) -> Result<Book, DbError> {
    let mut book = Book::new(seed.title);
    book.page_count = seed.pages;
    book.status = seed.status;
    book.rating = seed.rating;
    book.format = seed.format;
    repo.create_book(&book)?;
    for (i, name) in seed.authors.iter().enumerate() {
        repo.add_book_author(
            &Author::new(*name),
            &book.id,
            ContributorRole::Author,
            i as i32,
        )?;
    }
    Ok(book)
}

fn finish(
    repo: &BookRepository<'_>,
    book: &Book,
    started: DateTime<Utc>,
    finished: Option<DateTime<Utc>>,
    rating: Option<i32>,
    notes: Option<&str>,
) -> Result<(), DbError> {
    let mut s = ReadingSession::new(book.id);
    s.started_at = started;
    s.finished_at = finished;
    s.rating = rating;
    s.notes = notes.map(str::to_string);
    repo.create_reading_session(&s)
}

/// Fill an empty, open library with the demo data.
pub fn seed_demo_library(db: &Database, today: NaiveDate) -> Result<(), DbError> {
    let y = today.year();
    let repo = BookRepository::new(db);
    let tx = db.conn.unchecked_transaction()?;

    let dune = add(
        &repo,
        Seed {
            title: "Dune",
            authors: &["Frank Herbert"],
            pages: Some(896),
            status: ReadingStatus::Read,
            rating: Some(10),
            format: BookFormat::Physical,
        },
    )?;
    repo.add_isbn("9780441172719", &dune.id)?;
    db.conn.execute(
        "UPDATE books SET goodreads_id = '3', description = ?1 WHERE id = ?2",
        [
            "A desert planet, a noble family, and the spice.",
            &dune.id.to_string(),
        ],
    )?;
    repo.add_tag_to_book(&dune.id, "sci-fi")?;
    repo.add_typed_tag_to_book(&dune.id, "dark", TagType::Mood)?;
    finish(
        &repo,
        &dune,
        utc(y, 1, 2),
        Some(utc(y, 1, 20)),
        Some(10),
        Some("Still great."),
    )?;
    finish(&repo, &dune, utc(y, 3, 1), Some(utc(y, 3, 10)), None, None)?;

    let godel = add(
        &repo,
        Seed {
            title: "Gödel's Proof",
            authors: &["Ernest Nagel", "James R. Newman"],
            pages: Some(129),
            status: ReadingStatus::Read,
            rating: Some(8),
            format: BookFormat::Physical,
        },
    )?;
    repo.add_tag_to_book(&godel.id, "math")?;
    finish(
        &repo,
        &godel,
        utc(y - 1, 10, 20),
        Some(utc(y - 1, 11, 5)),
        Some(8),
        None,
    )?;

    let neuromancer = add(
        &repo,
        Seed {
            title: "Neuromancer",
            authors: &["William Gibson"],
            pages: Some(271),
            status: ReadingStatus::WantToRead,
            rating: None,
            format: BookFormat::Ebook,
        },
    )?;
    repo.add_tag_to_book(&neuromancer.id, "dark")?;
    repo.add_tag_to_book(&neuromancer.id, "cyberpunk")?;

    let hail_mary = add(
        &repo,
        Seed {
            title: "Project Hail Mary",
            authors: &["Andy Weir"],
            pages: Some(496),
            status: ReadingStatus::Reading,
            rating: None,
            format: BookFormat::Physical,
        },
    )?;
    finish(&repo, &hail_mary, utc(y - 1, 12, 1), None, None, None)?;
    let hail_mary_session: String = db.conn.query_row(
        "SELECT id FROM reading_sessions WHERE book_id = ?1",
        [hail_mary.id.to_string()],
        |r| r.get(0),
    )?;
    for (value, day) in [(120, 3), (250, 9)] {
        let mut p = ReadingProgress::new(hail_mary.id, ProgressType::Page, value);
        p.session_id = Uuid::parse_str(&hail_mary_session).ok();
        p.logged_at = utc(y - 1, 12, day);
        repo.log_progress(&p)?;
    }

    add(
        &repo,
        Seed {
            title: "The Art of War",
            authors: &["Sun Tzu"],
            pages: Some(68),
            status: ReadingStatus::Abandoned,
            rating: Some(6),
            format: BookFormat::Audiobook,
        },
    )?;
    add(
        &repo,
        Seed {
            title: "Good Omens",
            authors: &["Neil Gaiman", "Terry Pratchett"],
            pages: Some(400),
            status: ReadingStatus::OnHold,
            rating: None,
            format: BookFormat::Physical,
        },
    )?;
    // Marked read with no finish date, like a Goodreads import.
    add(
        &repo,
        Seed {
            title: "Imported Classic",
            authors: &["Undated Author"],
            pages: Some(300),
            status: ReadingStatus::Read,
            rating: Some(7),
            format: BookFormat::Physical,
        },
    )?;
    let deleted = add(
        &repo,
        Seed {
            title: "Deleted Book",
            authors: &["Gone Author"],
            pages: Some(222),
            status: ReadingStatus::Read,
            rating: None,
            format: BookFormat::Physical,
        },
    )?;
    finish(
        &repo,
        &deleted,
        utc(y, 2, 1),
        Some(utc(y, 2, 3)),
        None,
        None,
    )?;
    repo.delete_book(&deleted.id)?;

    for i in 1..=FILLER_BOOKS {
        add(
            &repo,
            Seed {
                title: &format!("Library Book {i:03}"),
                authors: &["Filler Author"],
                pages: None,
                status: ReadingStatus::WantToRead,
                rating: None,
                format: BookFormat::Physical,
            },
        )?;
    }

    repo.add_book_to_shelf(&dune.id, "Favorites")?;
    repo.add_book_to_shelf(&neuromancer.id, "Favorites")?;
    let long_reads =
        SmartFilter::parse("pages:>400").map_err(|e| DbError::InvalidOperation(e.to_string()))?;
    repo.create_smart_shelf("Long reads", &long_reads)?;

    tx.commit()?;
    Ok(())
}

/// Create a new demo library file at `path`, seeded for `today`. Never touches an existing
/// file: the library is built next to it and published with a hard link, which fails if
/// `path` exists. On any failure nothing is left at `path`.
pub fn create_demo_library(path: &Path, today: NaiveDate) -> Result<(), DbError> {
    create_demo_library_with(path, today, seed_demo_library)
}

/// Create a new library at `path` with `count` generated books ("Large Book 0001" …), each with
/// a valid ISBN-13 and an author, for checking a large grid (#267). Same safety as
/// [`create_demo_library`].
pub fn create_large_library(path: &Path, today: NaiveDate, count: usize) -> Result<(), DbError> {
    create_demo_library_with(path, today, |db, _| seed_large_library(db, count))
}

/// Seed `count` generated books in one transaction.
pub fn seed_large_library(db: &Database, count: usize) -> Result<(), DbError> {
    let tx = db.conn.unchecked_transaction()?;
    let repo = BookRepository::new(db);
    for i in 1..=count {
        let mut book = Book::new(format!("Large Book {i:04}"));
        book.page_count = Some(100 + (i % 400) as i32);
        repo.create_book(&book)?;
        repo.add_book_author(
            &Author::new(format!("Author {:02}", i % 50)),
            &book.id,
            ContributorRole::Author,
            0,
        )?;
        repo.add_isbn(&generated_isbn(i), &book.id)?;
    }
    tx.commit()?;
    Ok(())
}

/// A valid ISBN-13 (978 prefix) numbered `n`.
fn generated_isbn(n: usize) -> String {
    let body = format!("978{:09}", n % 1_000_000_000);
    let sum: u32 = body
        .bytes()
        .enumerate()
        .map(|(i, b)| u32::from(b - b'0') * if i % 2 == 0 { 1 } else { 3 })
        .sum();
    format!("{body}{}", (10 - sum % 10) % 10)
}

fn create_demo_library_with(
    path: &Path,
    today: NaiveDate,
    seed: impl FnOnce(&Database, NaiveDate) -> Result<(), DbError>,
) -> Result<(), DbError> {
    if path.exists() {
        return Err(DbError::InvalidOperation(format!(
            "{} already exists",
            path.display()
        )));
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| DbError::Io(format!("invalid path: {}", path.display())))?;
    let staging = path.with_file_name(format!(".{name}.seeding-{}", Uuid::now_v7()));
    let cleanup = |p: &Path| {
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let _ = std::fs::remove_file(format!("{}{suffix}", p.display()));
        }
    };
    let result = (|| {
        {
            let db = Database::open(&staging)?;
            seed(&db, today)?;
        }
        crate::normalize_to_single_file(&staging)?;
        std::fs::hard_link(&staging, path).map_err(|e| DbError::Io(e.to_string()))
    })();
    cleanup(&staging);
    result
}

#[cfg(test)]
mod tests {

    #[test]
    fn the_large_library_has_valid_isbns() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("large.db");
        create_large_library(&path, chrono::Utc::now().date_naive(), 1000).unwrap();
        let db = Database::open(&path).unwrap();
        let books: i64 = db
            .conn
            .query_row("SELECT COUNT(*) FROM books", [], |r| r.get(0))
            .unwrap();
        assert_eq!(books, 1000);
        let isbns: Vec<String> = db
            .conn
            .prepare("SELECT isbn FROM isbns")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        assert_eq!(isbns.len(), 1000);
        assert!(
            isbns
                .iter()
                .all(|i| toku_core::Isbn::parse_strict(i).is_ok())
        );
    }

    use super::*;

    fn today() -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()
    }

    #[test]
    fn creates_a_library_and_never_overwrites() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        create_demo_library(&path, today()).unwrap();
        let report = crate::inspect_library(&path).unwrap();
        assert_eq!(report.counts["books"], 130); // 129 live + 1 deleted
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            1,
            "no staging left"
        );

        let before = std::fs::read(&path).unwrap();
        assert!(create_demo_library(&path, today()).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn a_failed_seed_leaves_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let err = create_demo_library_with(&path, today(), |_, _| {
            Err(DbError::InvalidOperation("boom".into()))
        });
        assert!(err.is_err());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
