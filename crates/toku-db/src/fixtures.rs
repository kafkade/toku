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
//! - Imported Classic has a publisher ("Penguin Classics"), a read count of 3, a two-line
//!   review, and two notes (the newer of them two lines); no other book has any of these.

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
    add_with(repo, seed, |_| {})
}

/// `add`, with `fill` setting fields `Seed` doesn't carry before the book is created.
fn add_with(
    repo: &BookRepository<'_>,
    seed: Seed<'_>,
    fill: impl FnOnce(&mut Book),
) -> Result<Book, DbError> {
    let mut book = Book::new(seed.title);
    book.page_count = seed.pages;
    book.status = seed.status;
    book.rating = seed.rating;
    book.format = seed.format;
    fill(&mut book);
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
    s.started_at = Some(started);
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
    // Marked read with no finish date, like a Goodreads import, with what Goodreads also
    // brings: a publisher, a read count, a review, and private notes (#330).
    let classic = add_with(
        &repo,
        Seed {
            title: "Imported Classic",
            authors: &["Undated Author"],
            pages: Some(300),
            status: ReadingStatus::Read,
            rating: Some(7),
            format: BookFormat::Physical,
        },
        |book| {
            book.publisher = Some("Penguin Classics".to_string());
            book.read_count = Some(3);
        },
    )?;
    crate::insert_review(
        db,
        &Uuid::now_v7(),
        &classic.id,
        "A slow start, then impossible to put down.\nThe ending still surprises me.",
    )?;
    crate::insert_note(db, &Uuid::now_v7(), &classic.id, "Lent to Sam in 2019.")?;
    crate::insert_note(
        db,
        &Uuid::now_v7(),
        &classic.id,
        "Reread for the book club.\nChapter 12 is the best part.",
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

/// Books in the performance fixture (N-06).
pub const PERF_BOOKS: usize = 5_000;
/// Progress entries in the performance fixture (N-06).
pub const PERF_PROGRESS: usize = 50_000;

/// Create a new library at `path` shaped like a long-time reader's (N-06, #279): `books`
/// books and `progress` progress entries, with authors, ISBNs, tags, shelves, and readings
/// spread over fifteen years. Deterministic for a given `today`. Same safety as
/// [`create_demo_library`].
pub fn create_perf_library(
    path: &Path,
    today: NaiveDate,
    books: usize,
    progress: usize,
) -> Result<(), DbError> {
    create_demo_library_with(path, today, |db, today| {
        seed_perf_library(db, today, books, progress)
    })
}

/// A small deterministic generator (no `rand` dependency; the fixture must be reproducible).
struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

const PERF_WORDS: &[&str] = &[
    "Night",
    "River",
    "Glass",
    "Empire",
    "Winter",
    "Garden",
    "Silent",
    "Iron",
    "Paper",
    "Star",
    "Harbor",
    "Shadow",
    "Golden",
    "Last",
    "Hidden",
    "Salt",
    "Northern",
    "Orchard",
    "Ember",
    "Atlas",
    "Memory",
    "Signal",
    "Quiet",
    "Distant",
    "Lantern",
    "Tide",
    "Cartographer",
    "Ash",
];
const PERF_TAGS: &[&str] = &[
    "fiction",
    "non-fiction",
    "sci-fi",
    "fantasy",
    "history",
    "philosophy",
    "poetry",
    "mystery",
    "biography",
    "essays",
    "classics",
    "science",
    "travel",
    "memoir",
    "math",
    "economics",
    "art",
    "design",
    "japan",
    "translated",
    "short-stories",
    "horror",
    "romance",
    "politics",
    "nature",
    "music",
    "programming",
    "cooking",
    "graphic-novel",
    "plays",
    "religion",
    "psychology",
    "language",
    "architecture",
    "film",
    "sport",
    "adventure",
    "humor",
    "crime",
    "war",
];
const PERF_MOODS: &[&str] = &[
    "dark",
    "hopeful",
    "funny",
    "tense",
    "reflective",
    "sad",
    "adventurous",
    "mysterious",
];
const PERF_SHELVES: &[&str] = &[
    "Favorites",
    "To Reread",
    "Owned",
    "Library Loans",
    "Book Club Picks",
    "Gifts",
    "Signed",
    "Kindle",
    "Audible",
    "Reference",
];

/// Seed the performance library in one transaction. Books are "Perf Book 0001: <words>";
/// about 30% are read (some reread), 3% reading, 3% on hold, 4% abandoned, the rest want to
/// read. Every reading book has one open reading; rereads never overlap. Exactly `progress`
/// entries are spread over the readings (pages, percent, or minutes by format), inside each
/// reading's dates and never past the book's length. The shape is deterministic; ids and
/// timestamps of creation are not.
pub fn seed_perf_library(
    db: &Database,
    today: NaiveDate,
    books: usize,
    progress: usize,
) -> Result<(), DbError> {
    let tx = db.conn.unchecked_transaction()?;
    let repo = BookRepository::new(db);
    let mut rng = Lcg(0x70_6B_75);
    let end = utc(today.year(), today.month(), today.day());
    let span_days = 15 * 365;
    let authors = (books / 4).max(1);

    struct Reading {
        book_id: Uuid,
        session_id: Uuid,
        progress_type: ProgressType,
        goal: i32,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    }
    let mut readings: Vec<Reading> = Vec::new();

    for i in 1..=books {
        let title = format!(
            "Perf Book {i:04}: {} {}",
            PERF_WORDS[rng.below(PERF_WORDS.len())],
            PERF_WORDS[rng.below(PERF_WORDS.len())]
        );
        let mut book = Book::new(title);
        book.created_at = end - chrono::Duration::days(rng.below(span_days) as i64);
        book.updated_at = book.created_at;
        let pages = 80 + rng.below(820) as i32;
        book.page_count = Some(pages);
        book.format = match rng.below(10) {
            0..=5 => BookFormat::Physical,
            6..=8 => BookFormat::Ebook,
            _ => BookFormat::Audiobook,
        };
        book.status = match rng.below(100) {
            0..=29 => ReadingStatus::Read,
            30..=32 => ReadingStatus::Reading,
            33..=35 => ReadingStatus::OnHold,
            36..=39 => ReadingStatus::Abandoned,
            _ => ReadingStatus::WantToRead,
        };
        if matches!(book.status, ReadingStatus::Read | ReadingStatus::Abandoned) {
            book.rating = Some(1 + rng.below(10) as i32);
        }
        if book.format == BookFormat::Audiobook {
            book.duration_minutes = Some(300 + rng.below(900) as i32);
        }
        repo.create_book(&book)?;
        let author_count = if rng.below(8) == 0 { 2 } else { 1 };
        for position in 0..author_count {
            let n = rng.below(authors);
            repo.add_book_author(
                &Author::new(format!(
                    "Author {n:04} {}",
                    PERF_WORDS[n % PERF_WORDS.len()]
                )),
                &book.id,
                ContributorRole::Author,
                position,
            )?;
        }
        repo.add_isbn(&generated_isbn(1_000_000 + i), &book.id)?;
        for _ in 0..rng.below(4) {
            repo.add_tag_to_book(&book.id, PERF_TAGS[rng.below(PERF_TAGS.len())])?;
        }
        if rng.below(4) == 0 {
            repo.add_typed_tag_to_book(
                &book.id,
                PERF_MOODS[rng.below(PERF_MOODS.len())],
                TagType::Mood,
            )?;
        }
        if rng.below(5) == 0 {
            repo.add_book_to_shelf(&book.id, PERF_SHELVES[rng.below(PERF_SHELVES.len())])?;
        }

        let progress_type = match book.format {
            BookFormat::Audiobook => ProgressType::Duration,
            BookFormat::Ebook if rng.below(2) == 0 => ProgressType::Percent,
            _ => ProgressType::Page,
        };
        let goal = match progress_type {
            ProgressType::Percent => 100,
            ProgressType::Duration => book.duration_minutes.unwrap_or(600),
            ProgressType::Chapter => 30,
            _ => pages,
        };
        let days = |n: usize| chrono::Duration::days(n as i64);
        // Readings as ordered, non-overlapping (start, finish) windows; the last one stays open
        // for Reading, On Hold, and Abandoned (they can resume).
        let mut windows: Vec<(DateTime<Utc>, Option<DateTime<Utc>>)> = Vec::new();
        match book.status {
            ReadingStatus::WantToRead => {}
            ReadingStatus::Reading => windows.push((end - days(1 + rng.below(60)), None)),
            ReadingStatus::OnHold | ReadingStatus::Abandoned => {
                windows.push((end - days(60 + rng.below(span_days - 60)), None));
            }
            ReadingStatus::Read => {
                let start = end - days(200 + rng.below(span_days - 200));
                let finish = start + days(3 + rng.below(40));
                windows.push((start, Some(finish)));
                let again = finish + days(30 + rng.below(400));
                if rng.below(10) == 0 && again + days(45) < end {
                    windows.push((again, Some(again + days(3 + rng.below(40)))));
                }
            }
        }
        for (started, finished) in windows {
            let mut s = ReadingSession::new(book.id);
            s.started_at = Some(started);
            s.finished_at = finished;
            s.rating = finished.and(book.rating);
            repo.create_reading_session(&s)?;
            readings.push(Reading {
                book_id: book.id,
                session_id: s.id,
                progress_type,
                goal,
                from: started,
                to: finished.unwrap_or(end),
            });
        }
    }

    // Spread progress evenly over the readings: rising values, logged inside each reading.
    if progress > 0 && readings.is_empty() {
        return Err(DbError::InvalidOperation(
            "no readings to log progress on".into(),
        ));
    }
    let base = progress / readings.len().max(1);
    let extra = progress % readings.len().max(1);
    for (k, r) in readings.iter().enumerate() {
        let count = base + usize::from(k < extra);
        let span = (r.to - r.from).num_seconds().max(1);
        for step in 1..=count {
            let at = step as i64 * span / (count as i64 + 1);
            let value = (r.goal as i64 * step as i64 / (count as i64 + 1)).max(1) as i32;
            let mut p = ReadingProgress::new(r.book_id, r.progress_type, value);
            p.session_id = Some(r.session_id);
            p.logged_at = r.from + chrono::Duration::seconds(at);
            repo.log_progress(&p)?;
        }
    }

    let favourites =
        SmartFilter::parse("rating:>=8").map_err(|e| DbError::InvalidOperation(e.to_string()))?;
    repo.create_smart_shelf("Loved", &favourites)?;
    let long_reads =
        SmartFilter::parse("pages:>600").map_err(|e| DbError::InvalidOperation(e.to_string()))?;
    repo.create_smart_shelf("Long reads", &long_reads)?;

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
    fn the_perf_library_has_consistent_reading_histories() {
        let db = Database::open_in_memory().unwrap();
        seed_perf_library(&db, today(), 600, 6_000).unwrap();
        let count = |sql: &str| -> i64 { db.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM books"), 600);
        assert_eq!(count("SELECT COUNT(*) FROM reading_progress"), 6_000);
        assert_eq!(
            count("SELECT COUNT(*) FROM reading_progress WHERE session_id IS NULL"),
            0
        );
        // Reading, On Hold, and Abandoned books have exactly one open reading; others none.
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM books b WHERE (SELECT COUNT(*) FROM reading_sessions s
                 WHERE s.book_id = b.id AND s.finished_at IS NULL)
                 != (b.status IN ('reading', 'on-hold', 'abandoned'))"
            ),
            0
        );
        // Rereads never overlap.
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM reading_sessions a JOIN reading_sessions b
                 ON a.book_id = b.book_id AND a.id < b.id
                 AND a.started_at < COALESCE(b.finished_at, '9999')
                 AND b.started_at < COALESCE(a.finished_at, '9999')"
            ),
            0
        );
        // Progress is logged inside its own reading, on the same book, within the book's length.
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM reading_progress p JOIN reading_sessions s
                 ON s.id = p.session_id JOIN books b ON b.id = p.book_id
                 WHERE s.book_id != p.book_id OR p.logged_at < s.started_at
                 OR (s.finished_at IS NOT NULL AND p.logged_at > s.finished_at)
                 OR p.value < 1
                 OR (p.progress_type = 'page' AND p.value > b.page_count)
                 OR (p.progress_type = 'percent' AND p.value > 100)
                 OR (p.progress_type = 'duration' AND p.value > b.duration_minutes)"
            ),
            0
        );
        let statuses = count("SELECT COUNT(DISTINCT status) FROM books");
        assert_eq!(statuses, 5, "every status is represented");
    }

    #[test]
    fn the_perf_library_needs_readings_for_progress() {
        let db = Database::open_in_memory().unwrap();
        assert!(seed_perf_library(&db, today(), 0, 10).is_err());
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
