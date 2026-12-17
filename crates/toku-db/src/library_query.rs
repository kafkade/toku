//! Paged, filtered library queries and the book detail used by the apps (R-07).
//!
//! Everything a library screen needs comes from one call: full-text search, filters by
//! status, tag, and shelf (regular or smart), a stable sort, and a page with the total count.

use std::collections::HashMap;
use std::str::FromStr;

use rusqlite::{OptionalExtension, params_from_iter};
use serde::{Deserialize, Serialize};
use toku_core::{ReadingStatus, SmartFilter};
use uuid::Uuid;

use crate::repo::{build_filter_sql, row_to_reading_progress, row_to_reading_session};
use crate::{Database, DbError};

/// Largest page a caller can ask for.
pub const MAX_PAGE_SIZE: u32 = 500;
/// Page size when the caller doesn't say.
pub const DEFAULT_PAGE_SIZE: u32 = 100;
/// Most recent progress entries returned with a book's detail.
pub const DETAIL_PROGRESS_LIMIT: usize = 200;

/// Sort keys for [`BookQuery`]. Every sort ends with title and id, so paging is stable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BookSort {
    #[default]
    Title,
    Author,
    Rating,
    Status,
    Pages,
    DateAdded,
}

/// A page of the library: search text, filters, sort, and paging. Every field is optional.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct BookQuery {
    /// Words to find in titles, subtitles, descriptions, and author names (prefix match).
    pub text: Option<String>,
    /// Reading status (`want-to-read`, `reading`, `read`, `abandoned`, `on-hold`).
    pub status: Option<String>,
    /// Tag name (case-insensitive) and, optionally, its type (`general`, `mood`, ...).
    pub tag: Option<String>,
    pub tag_type: Option<String>,
    /// Shelf name; smart shelves apply their filter.
    pub shelf: Option<String>,
    pub sort: BookSort,
    pub descending: bool,
    /// Page size (default 100, at most 500).
    pub limit: Option<u32>,
    pub offset: u32,
}

/// A book as shown in a library list or grid.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BookListItem {
    pub id: String,
    pub title: String,
    pub subtitle: Option<String>,
    pub status: String,
    pub rating: Option<i32>,
    pub page_count: Option<i32>,
    pub format: String,
    pub pub_date: Option<String>,
    pub language: Option<String>,
    /// Contributor names, authors first, in their stored order.
    pub authors: Vec<String>,
    pub created_at: String,
    /// The book's place in the library in the order books were added (1 = the first live
    /// book): a quiet catalogue number. It closes up when a book is deleted.
    pub catalog_number: u32,
}

/// One page of results.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BookPage {
    /// Books matching the query (all pages).
    pub total: usize,
    pub offset: u32,
    pub books: Vec<BookListItem>,
    /// Whether the search text had any searchable words (punctuation alone is ignored).
    pub text_applied: bool,
}

/// Turn user input into a safe FTS5 expression, or `None` if nothing searchable is left.
///
/// The input is split on whitespace only; each chunk becomes a quoted prefix phrase, so
/// SQLite's own tokenizer splits it exactly as it split the index (diacritics, decomposed
/// characters, `sci-fi`, `Gödel's`). A chunk that the tokenizer turns into no tokens (only
/// punctuation, a lone combining mark) would be an empty phrase that matches nothing, so it is
/// dropped; SQLite itself decides, through a connection-local scratch FTS5 table that uses the
/// same tokenizer as `books_fts`.
pub fn fts_expression(conn: &rusqlite::Connection, text: &str) -> Result<Option<String>, DbError> {
    let mut phrases = Vec::new();
    for chunk in text.split_whitespace() {
        if !emits_tokens(conn, chunk)? {
            continue;
        }
        phrases.push(format!("\"{}\"*", chunk.replace('"', "\"\"")));
    }
    Ok((!phrases.is_empty()).then(|| phrases.join(" AND ")))
}

/// Whether the `books_fts` tokenizer (default `unicode61`) produces any token for `chunk`.
fn emits_tokens(conn: &rusqlite::Connection, chunk: &str) -> Result<bool, DbError> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS temp.toku_tokenize USING fts5(x);
         CREATE VIRTUAL TABLE IF NOT EXISTS temp.toku_tokenize_vocab
             USING fts5vocab(temp, toku_tokenize, 'instance');
         DELETE FROM temp.toku_tokenize;",
    )?;
    conn.execute(
        "INSERT INTO temp.toku_tokenize(rowid, x) VALUES (1, ?1)",
        [chunk],
    )?;
    let n: i64 = conn.query_row("SELECT COUNT(*) FROM temp.toku_tokenize_vocab", [], |r| {
        r.get(0)
    })?;
    conn.execute("DELETE FROM temp.toku_tokenize", [])?;
    Ok(n > 0)
}

/// The library query behind every list, grid, and search screen.
pub fn query_books(db: &Database, query: &BookQuery) -> Result<BookPage, DbError> {
    // One read transaction: shelf lookup, count, page, and authors see the same data.
    let tx = db.conn.unchecked_transaction()?;

    let mut clauses: Vec<String> = vec!["b.deleted_at IS NULL".into()];
    let mut values: Vec<Box<dyn rusqlite::types::ToSql>> = Vec::new();
    let mut next: u32 = 1;
    let fts = match query.text.as_deref() {
        Some(text) => fts_expression(&tx, text)?,
        None => None,
    };
    if let Some(expr) = &fts {
        let i = bind(&mut values, &mut next, Box::new(expr.clone()));
        clauses.push(format!(
            "b.rowid IN (SELECT rowid FROM books_fts WHERE books_fts MATCH ?{i})"
        ));
    }

    if let Some(status) = non_empty(&query.status) {
        let parsed = ReadingStatus::from_str(status)
            .map_err(|_| DbError::InvalidOperation(format!("unknown status: {status}")))?;
        let i = bind(
            &mut values,
            &mut next,
            Box::new(parsed.as_str().to_string()),
        );
        clauses.push(format!("b.status = ?{i}"));
    }

    if let Some(tag) = non_empty(&query.tag) {
        let i = bind(&mut values, &mut next, Box::new(tag.to_string()));
        let type_clause = match non_empty(&query.tag_type) {
            Some(t) => {
                let j = bind(&mut values, &mut next, Box::new(t.to_string()));
                format!(" AND t.tag_type = ?{j}")
            }
            None => String::new(),
        };
        clauses.push(format!(
            "EXISTS (SELECT 1 FROM book_tags bt JOIN tags t ON t.id = bt.tag_id \
             WHERE bt.book_id = b.id AND t.name = ?{i} COLLATE NOCASE{type_clause})"
        ));
    }

    // Shelf names are unique as stored (case-sensitive), so match exactly.
    if let Some(shelf) = query.shelf.as_deref().filter(|s| !s.is_empty()) {
        let row: Option<(String, bool, Option<String>)> = tx
            .query_row(
                "SELECT id, is_smart, smart_filter FROM shelves WHERE name = ?1",
                [shelf],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        match row {
            None | Some((_, true, None)) => clauses.push("0".into()),
            Some((id, false, _)) => {
                let i = bind(&mut values, &mut next, Box::new(id));
                clauses.push(format!(
                    "EXISTS (SELECT 1 FROM book_shelves bs WHERE bs.book_id = b.id AND bs.shelf_id = ?{i})"
                ));
            }
            Some((_, true, Some(json))) => {
                let filter =
                    SmartFilter::from_json(&json).map_err(|e| DbError::Io(e.to_string()))?;
                let sql = build_filter_sql(&filter.expression, &mut values, &mut next);
                clauses.push(format!("({sql})"));
            }
        }
    }

    let where_sql = clauses.join(" AND ");

    let total: i64 = tx.query_row(
        &format!("SELECT COUNT(*) FROM books b WHERE {where_sql}"),
        params_from_iter(values.iter().map(|v| v.as_ref())),
        |r| r.get(0),
    )?;

    let limit = query
        .limit
        .unwrap_or(DEFAULT_PAGE_SIZE)
        .clamp(1, MAX_PAGE_SIZE);
    let dir = if query.descending { "DESC" } else { "ASC" };
    let key = match query.sort {
        BookSort::Title => None,
        BookSort::Author => Some(
            "(SELECT COALESCE(a.sort_name, a.name) COLLATE NOCASE FROM book_authors ba \
             JOIN authors a ON a.id = ba.author_id WHERE ba.book_id = b.id \
             ORDER BY ba.role <> 'author', ba.position, a.name, a.id LIMIT 1)",
        ),
        BookSort::Rating => Some("b.rating"),
        BookSort::Status => Some("b.status"),
        BookSort::Pages => Some("b.page_count"),
        BookSort::DateAdded => Some("b.created_at"),
    };
    let order = match key {
        // Missing values go last in either direction.
        Some(k) => format!("({k}) IS NULL, ({k}) {dir}, b.title COLLATE NOCASE ASC, b.id ASC"),
        None => format!("b.title COLLATE NOCASE {dir}, b.id {dir}"),
    };
    let l = bind(&mut values, &mut next, Box::new(i64::from(limit)));
    let o = bind(&mut values, &mut next, Box::new(i64::from(query.offset)));

    let sql = format!(
        "SELECT b.id, b.title, b.subtitle, b.status, b.rating, b.page_count, b.format,
                b.pub_date, b.language, b.created_at
         FROM books b WHERE {where_sql} ORDER BY {order} LIMIT ?{l} OFFSET ?{o}"
    );
    let mut books: Vec<BookListItem> = {
        let mut stmt = tx.prepare(&sql)?;
        stmt.query_map(params_from_iter(values.iter().map(|v| v.as_ref())), |r| {
            Ok(BookListItem {
                id: r.get(0)?,
                title: r.get(1)?,
                subtitle: r.get(2)?,
                status: r.get(3)?,
                rating: r.get(4)?,
                page_count: r.get(5)?,
                format: r.get(6)?,
                pub_date: r.get(7)?,
                language: r.get(8)?,
                authors: Vec::new(),
                created_at: r.get(9)?,
                catalog_number: 0,
            })
        })?
        .collect::<Result<_, _>>()?
    };

    let ids: Vec<&str> = books.iter().map(|b| b.id.as_str()).collect();
    let mut authors = contributor_names(&tx, &ids)?;
    let numbers = catalog_numbers(&tx, &ids)?;
    for book in &mut books {
        book.authors = authors.remove(&book.id).unwrap_or_default();
        book.catalog_number = numbers.get(&book.id).copied().unwrap_or(0);
    }
    drop(tx);

    Ok(BookPage {
        total: usize::try_from(total).unwrap_or(0),
        offset: query.offset,
        books,
        text_applied: fts.is_some(),
    })
}

/// A book being read, as the Reading screen shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NowReadingItem {
    #[serde(flatten)]
    pub book: BookListItem,
    pub duration_minutes: Option<i32>,
    /// The latest entry of each progress type in the open reading, newest first.
    pub current_progress: Vec<ProgressEntry>,
    /// When the open reading started (RFC 3339).
    pub started_at: Option<String>,
}

/// What the Reading screen shows: the books being read (most recent activity first), the
/// newest Want to Read books, and how many readings finished in `year`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NowReading {
    /// The books being read, most recent activity first (at most 50).
    pub reading: Vec<NowReadingItem>,
    /// How many books are being read in all.
    pub reading_total: usize,
    pub want_to_read: Vec<BookListItem>,
    pub want_to_read_total: usize,
    pub finished_in_year: usize,
    /// Live books per status (`want-to-read`, `reading`, `read`, `on-hold`, `abandoned`).
    pub status_counts: std::collections::BTreeMap<String, usize>,
}

/// The Reading screen in one call: the 50 most recently active books being read (of all of
/// them, up to the page limit) and the `want` newest Want to Read books. `year` is a UTC year, counted as the statistics count dated finishes.
pub fn now_reading(db: &Database, year: i32, want: u32) -> Result<NowReading, DbError> {
    let reading_page = query_books(
        db,
        &BookQuery {
            status: Some("reading".into()),
            limit: Some(MAX_PAGE_SIZE),
            ..BookQuery::default()
        },
    )?;
    // The open reading and its latest entry of each progress type, as the book screen shows
    // them (one small indexed query per book, no full detail).
    let mut attempt_stmt = db.conn.prepare_cached(
        "SELECT id, started_at, finished_at FROM reading_sessions WHERE book_id = ?1
         ORDER BY created_at DESC, id DESC LIMIT 1",
    )?;
    let mut progress_stmt = db
        .conn
        .prepare_cached(crate::reading::OPEN_ATTEMPT_PROGRESS_SQL)?;
    let mut duration_stmt = db
        .conn
        .prepare_cached("SELECT duration_minutes FROM books WHERE id = ?1")?;
    let mut reading = Vec::with_capacity(reading_page.books.len());
    for book in reading_page.books {
        let attempt: Option<(String, Option<String>)> = attempt_stmt
            .query_row([&book.id], |r| Ok((r.get(1)?, r.get(2)?)))
            .optional()?;
        let started_at =
            attempt.and_then(|(started, finished)| finished.is_none().then_some(started));
        let mut seen = std::collections::HashSet::new();
        let current_progress = progress_stmt
            .query_map([&book.id], |r| Ok(row_to_reading_progress(r)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(Result::ok)
            .filter(|p| seen.insert(p.progress_type.as_str()))
            .map(|p| ProgressEntry {
                id: p.id.to_string(),
                session_id: p.session_id.map(|s| s.to_string()),
                progress_type: p.progress_type.as_str().to_string(),
                value: p.value,
                note: p.note,
                logged_at: p.logged_at.to_rfc3339(),
            })
            .collect();
        let duration_minutes: Option<i32> = duration_stmt.query_row([&book.id], |r| r.get(0))?;
        reading.push(NowReadingItem {
            book,
            duration_minutes,
            current_progress,
            started_at,
        });
    }
    // Most recent activity first: the latest progress, else the start of the reading.
    let activity = |r: &NowReadingItem| -> Option<chrono::DateTime<chrono::Utc>> {
        r.current_progress
            .iter()
            .map(|p| p.logged_at.as_str())
            .chain(r.started_at.as_deref())
            .filter_map(|d| crate::reading::parse_date(d).ok())
            .max()
    };
    reading.sort_by_key(|r| std::cmp::Reverse(activity(r)));
    reading.truncate(50);

    let want_page = query_books(
        db,
        &BookQuery {
            status: Some("want-to-read".into()),
            sort: BookSort::DateAdded,
            descending: true,
            limit: Some(want.max(1)),
            ..BookQuery::default()
        },
    )?;
    let from = format!("{year:04}-01-01T00:00:00+00:00");
    let to = format!("{:04}-01-01T00:00:00+00:00", year + 1);
    let finished: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM reading_sessions s JOIN books b ON b.id = s.book_id
         WHERE b.deleted_at IS NULL AND s.finished_at >= ?1 AND s.finished_at < ?2",
        [&from, &to],
        |r| r.get(0),
    )?;
    let status_counts = {
        let mut stmt = db.conn.prepare_cached(
            "SELECT status, COUNT(*) FROM books WHERE deleted_at IS NULL GROUP BY status",
        )?;
        stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                usize::try_from(r.get::<_, i64>(1)?).unwrap_or(0),
            ))
        })?
        .collect::<Result<_, _>>()?
    };
    Ok(NowReading {
        reading,
        reading_total: reading_page.total,
        status_counts,
        want_to_read: if want == 0 {
            Vec::new()
        } else {
            want_page.books
        },
        want_to_read_total: want_page.total,
        finished_in_year: usize::try_from(finished).unwrap_or(0),
    })
}

/// Append a bound value and return its `?N` index.
fn bind(
    values: &mut Vec<Box<dyn rusqlite::types::ToSql>>,
    next: &mut u32,
    value: Box<dyn rusqlite::types::ToSql>,
) -> u32 {
    values.push(value);
    let i = *next;
    *next += 1;
    i
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().map(str::trim).filter(|s| !s.is_empty())
}

/// Catalogue numbers (order added among live books) for the given books, in one query.
fn catalog_numbers(
    conn: &rusqlite::Connection,
    ids: &[&str],
) -> Result<HashMap<String, u32>, DbError> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let placeholders = (1..=ids.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut stmt = conn.prepare(&format!(
        "SELECT id, n FROM (SELECT id, ROW_NUMBER() OVER (ORDER BY created_at, id) AS n
         FROM books WHERE deleted_at IS NULL) WHERE id IN ({placeholders})"
    ))?;
    let rows = stmt.query_map(params_from_iter(ids.iter()), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Contributor names for the given books in one query: authors first, then stored order.
fn contributor_names(
    conn: &rusqlite::Connection,
    ids: &[&str],
) -> Result<HashMap<String, Vec<String>>, DbError> {
    let mut map: HashMap<String, Vec<String>> = HashMap::new();
    if ids.is_empty() {
        return Ok(map);
    }
    let placeholders = (1..=ids.len())
        .map(|i| format!("?{i}"))
        .collect::<Vec<_>>()
        .join(",");
    let mut stmt = conn.prepare(&format!(
        "SELECT ba.book_id, a.name FROM book_authors ba JOIN authors a ON a.id = ba.author_id
         WHERE ba.book_id IN ({placeholders})
         ORDER BY ba.book_id, ba.role <> 'author', ba.position, a.name, a.id"
    ))?;
    let rows = stmt.query_map(params_from_iter(ids.iter()), |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (book, name) = row?;
        let names = map.entry(book).or_default();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    Ok(map)
}

// ── Shelves ──────────────────────────────────────────────────────────────

/// A shelf with the number of (live) books on it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShelfSummary {
    pub name: String,
    pub is_smart: bool,
    pub book_count: usize,
}

/// All shelves by name, with book counts (smart shelves evaluate their filter).
pub fn list_shelves_with_counts(db: &Database) -> Result<Vec<ShelfSummary>, DbError> {
    let rows: Vec<(String, bool, Option<String>, i64)> = {
        let mut stmt = db.conn.prepare(
            "SELECT s.name, s.is_smart, s.smart_filter,
                    (SELECT COUNT(*) FROM book_shelves bs JOIN books b ON b.id = bs.book_id
                     WHERE bs.shelf_id = s.id AND b.deleted_at IS NULL)
             FROM shelves s ORDER BY s.name COLLATE NOCASE, s.id",
        )?;
        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<Result<_, _>>()?
    };
    rows.into_iter()
        .map(|(name, is_smart, filter, count)| {
            let book_count = if is_smart {
                match filter {
                    Some(_) => {
                        query_books(
                            db,
                            &BookQuery {
                                shelf: Some(name.clone()),
                                limit: Some(1),
                                ..Default::default()
                            },
                        )?
                        .total
                    }
                    None => 0,
                }
            } else {
                usize::try_from(count).unwrap_or(0)
            };
            Ok(ShelfSummary {
                name,
                is_smart,
                book_count,
            })
        })
        .collect()
}

// ── Book detail ──────────────────────────────────────────────────────────

/// A contributor and their role.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Contributor {
    pub name: String,
    pub role: String,
}

/// A tag on a book.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BookTag {
    pub name: String,
    pub tag_type: String,
}

/// A reading of the book (start to finish, or still open).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SessionEntry {
    pub id: String,
    /// `None` when the start isn't known (an imported finish date, ADR-018).
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub rating: Option<i32>,
    pub notes: Option<String>,
}

/// A progress log entry.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProgressEntry {
    pub id: String,
    /// The reading this entry belongs to, if linked.
    pub session_id: Option<String>,
    /// `page`, `percent`, `chapter`, or `duration` (minutes).
    pub progress_type: String,
    pub value: i32,
    pub note: Option<String>,
    pub logged_at: String,
}

/// A private note on the book (for example a Goodreads export's Private Notes).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BookNote {
    pub id: String,
    pub content: String,
    pub created_at: String,
}

/// Everything the book screen shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BookDetail {
    #[serde(flatten)]
    pub book: BookListItem,
    pub description: Option<String>,
    pub duration_minutes: Option<i32>,
    pub contributors: Vec<Contributor>,
    pub isbns: Vec<String>,
    pub goodreads_id: Option<String>,
    pub calibre_id: Option<i64>,
    pub publisher: Option<String>,
    /// How many times Goodreads says the book was read; it can exceed the finished readings,
    /// which have dates (D3 in `specs/001-lossless-goodreads-import`).
    pub read_count: Option<i32>,
    /// The book's review text (the newest live one; a book has at most one).
    pub review: Option<String>,
    /// The book's live notes, newest first.
    pub notes: Vec<BookNote>,
    pub tags: Vec<BookTag>,
    /// Regular shelves the book is on.
    pub shelves: Vec<String>,
    /// Readings, newest first.
    pub sessions: Vec<SessionEntry>,
    /// Most recent progress entries (at most [`DETAIL_PROGRESS_LIMIT`]), newest first.
    pub recent_progress: Vec<ProgressEntry>,
    /// Statuses the reading state machine allows next (R-08), in display order.
    pub available_transitions: Vec<String>,
    /// The latest entry of each progress type in the current (open) reading.
    pub current_progress: Vec<ProgressEntry>,
    /// The open reading's session id (the current attempt, when unfinished).
    pub open_session_id: Option<String>,
}

/// The detail of a live book, or `NotFound`.
pub fn book_detail(db: &Database, id: &Uuid) -> Result<BookDetail, DbError> {
    let tx = db.conn.unchecked_transaction()?;
    let id_str = id.to_string();
    let row = tx
        .query_row(
            "SELECT b.id, b.title, b.subtitle, b.status, b.rating, b.page_count, b.format,
                    b.pub_date, b.language, b.created_at, b.description, b.duration_minutes,
                    b.goodreads_id, b.calibre_id, b.publisher, b.read_count
             FROM books b WHERE b.id = ?1 AND b.deleted_at IS NULL",
            [&id_str],
            |r| {
                Ok((
                    BookListItem {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        subtitle: r.get(2)?,
                        status: r.get(3)?,
                        rating: r.get(4)?,
                        page_count: r.get(5)?,
                        format: r.get(6)?,
                        pub_date: r.get(7)?,
                        language: r.get(8)?,
                        authors: Vec::new(),
                        created_at: r.get(9)?,
                        catalog_number: 0,
                    },
                    r.get::<_, Option<String>>(10)?,
                    r.get::<_, Option<i32>>(11)?,
                    r.get::<_, Option<String>>(12)?,
                    r.get::<_, Option<i64>>(13)?,
                    r.get::<_, Option<String>>(14)?,
                    r.get::<_, Option<i32>>(15)?,
                ))
            },
        )
        .optional()?;
    let Some((
        mut book,
        description,
        duration_minutes,
        goodreads_id,
        calibre_id,
        publisher,
        read_count,
    )) = row
    else {
        return Err(DbError::NotFound(format!("book {id_str}")));
    };
    book.catalog_number = catalog_numbers(&tx, &[id_str.as_str()])?
        .get(&id_str)
        .copied()
        .unwrap_or(0);

    let contributors: Vec<Contributor> = {
        let mut stmt = tx.prepare(
            "SELECT a.name, ba.role FROM book_authors ba JOIN authors a ON a.id = ba.author_id
             WHERE ba.book_id = ?1 ORDER BY ba.role <> 'author', ba.position, a.name, a.id",
        )?;
        stmt.query_map([&id_str], |r| {
            Ok(Contributor {
                name: r.get(0)?,
                role: r.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };
    for c in &contributors {
        if !book.authors.contains(&c.name) {
            book.authors.push(c.name.clone());
        }
    }

    let strings = |sql: &str| -> Result<Vec<String>, DbError> {
        let mut stmt = tx.prepare(sql)?;
        let v = stmt
            .query_map([&id_str], |r| r.get::<_, String>(0))?
            .collect::<Result<_, _>>()?;
        Ok(v)
    };
    let isbns = strings("SELECT isbn FROM isbns WHERE book_id = ?1 ORDER BY isbn")?;
    let shelves = strings(
        "SELECT s.name FROM book_shelves bs JOIN shelves s ON s.id = bs.shelf_id
         WHERE bs.book_id = ?1 ORDER BY s.name COLLATE NOCASE",
    )?;

    // Blank text (spaces, tabs, line breaks) shows as nothing, so it's left out like a
    // missing value. Ties on the timestamp fall back to insertion order (rowid).
    let review: Option<String> = tx
        .query_row(
            "SELECT content FROM reviews
             WHERE book_id = ?1 AND deleted_at IS NULL AND TRIM(COALESCE(content, ''), ' ' || char(9, 10, 13)) <> ''
             ORDER BY updated_at DESC, rowid DESC LIMIT 1",
            [&id_str],
            |r| r.get(0),
        )
        .optional()?;
    let notes: Vec<BookNote> = {
        let mut stmt = tx.prepare(
            "SELECT id, content, created_at FROM notes
             WHERE book_id = ?1 AND deleted_at IS NULL AND TRIM(content, ' ' || char(9, 10, 13)) <> ''
             ORDER BY created_at DESC, rowid DESC",
        )?;
        stmt.query_map([&id_str], |r| {
            Ok(BookNote {
                id: r.get(0)?,
                content: r.get(1)?,
                created_at: r.get(2)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };

    let tags: Vec<BookTag> = {
        let mut stmt = tx.prepare(
            "SELECT t.name, t.tag_type FROM book_tags bt JOIN tags t ON t.id = bt.tag_id
             WHERE bt.book_id = ?1 ORDER BY t.tag_type, t.name COLLATE NOCASE",
        )?;
        stmt.query_map([&id_str], |r| {
            Ok(BookTag {
                name: r.get(0)?,
                tag_type: r.get(1)?,
            })
        })?
        .collect::<Result<_, _>>()?
    };

    let sessions: Vec<SessionEntry> = {
        let mut stmt = tx.prepare(
            "SELECT id, book_id, started_at, finished_at, start_page, end_page, rating, notes,
                    created_at
             FROM reading_sessions WHERE book_id = ?1
             ORDER BY COALESCE(finished_at, started_at) DESC, id DESC",
        )?;
        stmt.query_map([&id_str], |r| Ok(row_to_reading_session(r)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(Result::ok)
            .map(|s| SessionEntry {
                id: s.id.to_string(),
                started_at: s.started_at.map(|d| d.to_rfc3339()),
                finished_at: s.finished_at.map(|f| f.to_rfc3339()),
                rating: s.rating,
                notes: s.notes,
            })
            .collect()
    };

    let recent_progress: Vec<ProgressEntry> = {
        let mut stmt = tx.prepare(
            "SELECT id, book_id, session_id, progress_type, value, note, logged_at, created_at
             FROM reading_progress WHERE book_id = ?1
             ORDER BY logged_at DESC, id DESC LIMIT ?2",
        )?;
        stmt.query_map(
            rusqlite::params![&id_str, DETAIL_PROGRESS_LIMIT as i64],
            |r| Ok(row_to_reading_progress(r)),
        )?
        .collect::<Result<Vec<_>, _>>()?
        .into_iter()
        .filter_map(Result::ok)
        .map(|p| ProgressEntry {
            id: p.id.to_string(),
            session_id: p.session_id.map(|s| s.to_string()),
            progress_type: p.progress_type.as_str().to_string(),
            value: p.value,
            note: p.note,
            logged_at: p.logged_at.to_rfc3339(),
        })
        .collect()
    };
    let current_progress: Vec<ProgressEntry> = {
        let mut stmt = tx.prepare(crate::reading::OPEN_ATTEMPT_PROGRESS_SQL)?;
        let mut seen = std::collections::HashSet::new();
        stmt.query_map([&id_str], |r| Ok(row_to_reading_progress(r)))?
            .collect::<Result<Vec<_>, _>>()?
            .into_iter()
            .filter_map(Result::ok)
            .filter(|p| seen.insert(p.progress_type.as_str()))
            .map(|p| ProgressEntry {
                id: p.id.to_string(),
                session_id: p.session_id.map(|s| s.to_string()),
                progress_type: p.progress_type.as_str().to_string(),
                value: p.value,
                note: p.note,
                logged_at: p.logged_at.to_rfc3339(),
            })
            .collect()
    };
    let available_transitions = ReadingStatus::from_str(&book.status)
        .map(|s| {
            crate::reading::available_transitions(s)
                .into_iter()
                .map(|t| t.as_str().to_string())
                .collect()
        })
        .unwrap_or_default();
    let open_session_id = crate::reading::ReadingTracker::new(db)
        .current_attempt(id)?
        .filter(|s| s.finished_at.is_none())
        .map(|s| s.id.to_string());
    drop(tx);

    Ok(BookDetail {
        book,
        open_session_id,
        available_transitions,
        current_progress,
        description,
        duration_minutes,
        contributors,
        isbns,
        goodreads_id,
        calibre_id,
        publisher: publisher.filter(|p| !p.trim().is_empty()),
        read_count,
        review,
        notes,
        tags,
        shelves,
        sessions,
        recent_progress,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{FILLER_BOOKS, seed_demo_library};
    use chrono::NaiveDate;

    fn demo() -> Database {
        let db = Database::open_in_memory().unwrap();
        seed_demo_library(&db, NaiveDate::from_ymd_opt(2026, 6, 15).unwrap()).unwrap();
        db
    }

    fn titles(page: &BookPage) -> Vec<&str> {
        page.books.iter().map(|b| b.title.as_str()).collect()
    }

    fn q(f: impl FnOnce(&mut BookQuery)) -> BookQuery {
        let mut query = BookQuery::default();
        f(&mut query);
        query
    }

    #[test]
    fn pages_through_the_whole_library_in_title_order() {
        let db = demo();
        let first = query_books(&db, &BookQuery::default()).unwrap();
        assert_eq!(first.total, 7 + FILLER_BOOKS);
        assert_eq!(first.books.len(), 100);
        assert_eq!(first.books[0].title, "Dune");
        assert!(!titles(&first).contains(&"The Art of War"));
        assert!(!titles(&first).contains(&"Deleted Book"));

        let second = query_books(&db, &q(|q| q.offset = 100)).unwrap();
        assert_eq!(second.books.len(), first.total - 100);
        assert_eq!(second.books.last().unwrap().title, "The Art of War");
        let mut all: Vec<&str> = titles(&first);
        all.extend(titles(&second));
        let unique: std::collections::HashSet<_> = all.iter().collect();
        assert_eq!(
            unique.len(),
            first.total,
            "no duplicates or gaps across pages"
        );
    }

    #[test]
    fn searches_titles_and_authors_with_prefixes_and_unicode() {
        let db = demo();
        let find = |text: &str| {
            let page = query_books(&db, &q(|q| q.text = Some(text.into()))).unwrap();
            titles(&page)
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(find("dun"), ["Dune"]);
        assert_eq!(find("herbert"), ["Dune"]);
        assert_eq!(find("pratchett omens"), ["Good Omens"]);
        assert_eq!(find("godel"), ["Gödel's Proof"]);
        assert_eq!(find("Gödel's"), ["Gödel's Proof"]);
        assert_eq!(find("Go\u{0308}del"), ["Gödel's Proof"]);
        assert_eq!(
            find("Dune \u{05B0}"),
            ["Dune"],
            "a lone mark adds no empty phrase"
        );
        assert_eq!(find("\"dune"), ["Dune"], "quotes can't break the query");
        assert_eq!(find("dune -"), ["Dune"]);
        assert!(find("zzzz").is_empty());

        let punct = query_books(&db, &q(|q| q.text = Some(" -- ! ".into()))).unwrap();
        assert!(!punct.text_applied);
        assert_eq!(punct.total, 7 + FILLER_BOOKS);
        assert!(
            query_books(&db, &q(|q| q.text = Some("dune".into())))
                .unwrap()
                .text_applied
        );
    }

    #[test]
    fn filters_by_status_tag_and_shelves() {
        let db = demo();
        let page = |f: &dyn Fn(&mut BookQuery)| {
            let mut query = BookQuery::default();
            f(&mut query);
            titles(&query_books(&db, &query).unwrap())
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            page(&|q| q.status = Some("read".into())),
            ["Dune", "Gödel's Proof", "Imported Classic"]
        );
        assert_eq!(
            page(&|q| q.status = Some("abandoned".into())),
            ["The Art of War"]
        );
        assert_eq!(page(&|q| q.status = Some("dnf".into())), ["The Art of War"]);
        assert_eq!(
            page(&|q| q.tag = Some("DARK".into())),
            ["Dune", "Neuromancer"]
        );
        assert_eq!(
            page(&|q| {
                q.tag = Some("dark".into());
                q.tag_type = Some("mood".into());
            }),
            ["Dune"]
        );
        assert_eq!(
            page(&|q| q.shelf = Some("Favorites".into())),
            ["Dune", "Neuromancer"]
        );
        assert_eq!(
            page(&|q| q.shelf = Some("Long reads".into())),
            ["Dune", "Project Hail Mary"]
        );
        assert!(page(&|q| q.shelf = Some("No such shelf".into())).is_empty());
        let repo = crate::BookRepository::new(&db);
        let art = query_books(&db, &q(|q| q.text = Some("art war".into()))).unwrap();
        repo.add_book_to_shelf(&Uuid::parse_str(&art.books[0].id).unwrap(), "favorites")
            .unwrap();
        assert_eq!(
            page(&|q| q.shelf = Some("favorites".into())),
            ["The Art of War"]
        );
        assert_eq!(
            page(&|q| q.shelf = Some("Favorites".into())),
            ["Dune", "Neuromancer"]
        );
        assert_eq!(
            page(&|q| {
                q.shelf = Some("Favorites".into());
                q.status = Some("want-to-read".into());
                q.text = Some("gibson".into());
            }),
            ["Neuromancer"]
        );
        assert!(query_books(&db, &q(|q| q.status = Some("nope".into()))).is_err());
    }

    #[test]
    fn sorts_are_stable_and_put_missing_values_last() {
        let db = demo();
        let sorted = |sort: BookSort, descending: bool| {
            let page = query_books(
                &db,
                &q(|q| {
                    q.sort = sort;
                    q.descending = descending;
                    q.limit = Some(500);
                }),
            )
            .unwrap();
            titles(&page)
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        let by_pages = sorted(BookSort::Pages, true);
        assert_eq!(&by_pages[..3], ["Dune", "Project Hail Mary", "Good Omens"]);
        assert!(by_pages.last().unwrap().starts_with("Library Book"));
        let by_rating = sorted(BookSort::Rating, true);
        assert_eq!(&by_rating[..2], ["Dune", "Gödel's Proof"]);
        let by_author = sorted(BookSort::Author, false);
        assert_eq!(
            by_author[0], "Library Book 001",
            "Author, Filler sorts first"
        );
        assert_eq!(sorted(BookSort::Title, true)[0], "The Art of War");
        assert_eq!(sorted(BookSort::DateAdded, false)[0], "Dune");
        assert_eq!(
            sorted(BookSort::Title, false),
            sorted(BookSort::Title, false)
        );
    }

    /// Date Added follows the date a book was added, including one an import carried over
    /// from Goodreads (#293), not the order rows were written.
    #[test]
    fn date_added_sort_follows_imported_dates() {
        let db = Database::open_in_memory().unwrap();
        let repo = crate::BookRepository::new(&db);
        for (title, added) in [
            ("Added in 2024", "2024-02-20T12:00:00Z"),
            ("Added in 2022", "2022-06-15T12:00:00Z"),
            ("Added in 2023", "2023-01-10T12:00:00Z"),
        ] {
            let mut book = toku_core::Book::new(title);
            book.created_at = chrono::DateTime::parse_from_rfc3339(added)
                .unwrap()
                .with_timezone(&chrono::Utc);
            repo.create_book(&book).unwrap();
        }
        let page = query_books(
            &db,
            &q(|q| {
                q.sort = BookSort::DateAdded;
                q.descending = true;
            }),
        )
        .unwrap();
        assert_eq!(
            titles(&page),
            ["Added in 2024", "Added in 2023", "Added in 2022"]
        );
    }

    #[test]
    fn lists_authors_and_shelf_counts() {
        let db = demo();
        let page = query_books(&db, &q(|q| q.text = Some("omens".into()))).unwrap();
        assert_eq!(page.books[0].authors, ["Neil Gaiman", "Terry Pratchett"]);
        let shelves = list_shelves_with_counts(&db).unwrap();
        let counts: Vec<(&str, bool, usize)> = shelves
            .iter()
            .map(|s| (s.name.as_str(), s.is_smart, s.book_count))
            .collect();
        assert_eq!(counts, [("Favorites", false, 2), ("Long reads", true, 2)]);
    }

    #[test]
    fn detail_has_identifiers_tags_shelves_and_history() {
        let db = demo();
        let id = |title: &str| {
            let page = query_books(&db, &q(|q| q.text = Some(title.into()))).unwrap();
            Uuid::parse_str(&page.books[0].id).unwrap()
        };
        let dune = book_detail(&db, &id("dune")).unwrap();
        assert_eq!(dune.isbns, ["9780441172719"]);
        assert_eq!(dune.goodreads_id.as_deref(), Some("3"));
        assert_eq!(dune.shelves, ["Favorites"]);
        let tags: Vec<(&str, &str)> = dune
            .tags
            .iter()
            .map(|t| (t.tag_type.as_str(), t.name.as_str()))
            .collect();
        assert_eq!(tags, [("general", "sci-fi"), ("mood", "dark")]);
        assert_eq!(dune.sessions.len(), 2);
        assert!(
            dune.sessions[0]
                .finished_at
                .as_deref()
                .unwrap()
                .starts_with("2026-03-10")
        );
        assert_eq!(dune.sessions[1].notes.as_deref(), Some("Still great."));

        let hail_mary = book_detail(&db, &id("hail mary")).unwrap();
        let progress: Vec<(&str, i32)> = hail_mary
            .recent_progress
            .iter()
            .map(|p| (p.progress_type.as_str(), p.value))
            .collect();
        assert_eq!(progress, [("page", 250), ("page", 120)]);
        assert_eq!(hail_mary.book.status, "reading");
        assert_eq!(
            hail_mary.available_transitions,
            ["read", "on-hold", "abandoned"]
        );
        assert_eq!(hail_mary.current_progress.len(), 1);
        assert_eq!(hail_mary.current_progress[0].value, 250);
        assert!(hail_mary.open_session_id.is_some());
        assert!(dune.open_session_id.is_none());
        assert_eq!(dune.available_transitions, ["reading"]);
        assert!(dune.current_progress.is_empty());

        let json = serde_json::to_value(&dune).unwrap();
        assert_eq!(json["title"], "Dune", "book fields are flattened");
        assert!(matches!(
            book_detail(&db, &Uuid::now_v7()),
            Err(DbError::NotFound(_))
        ));
    }

    #[test]
    fn detail_shows_publisher_read_count_review_and_notes() {
        let db = demo();
        let id = |title: &str| {
            let page = query_books(&db, &q(|q| q.text = Some(title.into()))).unwrap();
            Uuid::parse_str(&page.books[0].id).unwrap()
        };
        let classic_id = id("imported classic");
        let classic = book_detail(&db, &classic_id).unwrap();
        assert_eq!(classic.publisher.as_deref(), Some("Penguin Classics"));
        assert_eq!(classic.read_count, Some(3));
        assert_eq!(
            classic.review.as_deref(),
            Some("A slow start, then impossible to put down.\nThe ending still surprises me.")
        );
        let notes: Vec<&str> = classic.notes.iter().map(|n| n.content.as_str()).collect();
        assert_eq!(
            notes,
            [
                "Reread for the book club.\nChapter 12 is the best part.",
                "Lent to Sam in 2019."
            ],
            "newest first, line breaks kept"
        );

        let dune = book_detail(&db, &id("dune")).unwrap();
        assert_eq!(dune.publisher, None);
        assert_eq!(dune.read_count, None);
        assert_eq!(dune.review, None);
        assert!(dune.notes.is_empty());

        // Deleted and blank entries show as nothing; the newest live review wins.
        db.conn
            .execute(
                "UPDATE notes SET deleted_at = '2026-06-01T00:00:00+00:00'
                 WHERE content = 'Lent to Sam in 2019.'",
                [],
            )
            .unwrap();
        crate::insert_note(&db, &Uuid::now_v7(), &classic_id, "  \n ").unwrap();
        db.conn
            .execute(
                "UPDATE reviews SET deleted_at = '2026-06-01T00:00:00+00:00' WHERE book_id = ?1",
                [classic_id.to_string()],
            )
            .unwrap();
        let classic = book_detail(&db, &classic_id).unwrap();
        assert_eq!(classic.review, None);
        assert_eq!(classic.notes.len(), 1);
        crate::insert_review(&db, &Uuid::now_v7(), &classic_id, "Second thoughts.").unwrap();
        assert_eq!(
            book_detail(&db, &classic_id).unwrap().review.as_deref(),
            Some("Second thoughts.")
        );
        db.conn
            .execute(
                "UPDATE books SET publisher = '  ' WHERE id = ?1",
                [classic_id.to_string()],
            )
            .unwrap();
        assert_eq!(book_detail(&db, &classic_id).unwrap().publisher, None);

        let json = serde_json::to_value(book_detail(&db, &classic_id).unwrap()).unwrap();
        assert_eq!(json["read_count"], 3);
        assert_eq!(
            json["notes"][0]["content"],
            "Reread for the book club.\nChapter 12 is the best part."
        );
    }

    #[test]
    fn a_library_from_before_v5_is_searchable_by_author_after_migrating() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        {
            let mut conn = rusqlite::Connection::open(&path).unwrap();
            crate::database::migration_runner()
                .set_target(refinery::Target::Version(4))
                .run(&mut conn)
                .unwrap();
            conn.execute_batch(
                "INSERT INTO books (id, title, status, created_at, updated_at)
                     VALUES ('b1', 'Old Book', 'read', '2020-01-01', '2020-01-01');
                 INSERT INTO authors (id, name) VALUES ('a1', 'Ursula Le Guin');
                 INSERT INTO book_authors (book_id, author_id) VALUES ('b1', 'a1');",
            )
            .unwrap();
        }
        let db = Database::open_existing(&path).unwrap();
        let page = query_books(&db, &q(|q| q.text = Some("guin".into()))).unwrap();
        assert_eq!(titles(&page), ["Old Book"]);
    }

    #[test]
    fn now_reading_lists_current_books_with_progress_and_this_years_finishes() {
        let db = Database::open_in_memory().unwrap();
        crate::fixtures::seed_demo_library(
            &db,
            chrono::NaiveDate::from_ymd_opt(2026, 6, 15).unwrap(),
        )
        .unwrap();
        let now = now_reading(&db, 2026, 3).unwrap();
        let titles: Vec<&str> = now.reading.iter().map(|r| r.book.title.as_str()).collect();
        assert_eq!(titles, ["Project Hail Mary"]);
        assert_eq!(now.reading[0].current_progress[0].value, 250);
        assert!(now.reading[0].started_at.is_some());
        assert_eq!(
            now.finished_in_year, 2,
            "Dune twice; the deleted book's finish doesn't count"
        );
        assert_eq!(now.want_to_read.len(), 3);
        assert_eq!(
            now.want_to_read_total, 123,
            "Neuromancer and 122 filler books"
        );
        assert_eq!(now_reading(&db, 2025, 0).unwrap().finished_in_year, 1);
        assert_eq!(now.status_counts["want-to-read"], 123);
        assert_eq!(now.status_counts["read"], 3);
        assert_eq!(now.status_counts.values().sum::<usize>(), 129);
        assert!(now_reading(&db, 2025, 0).unwrap().want_to_read.is_empty());
    }

    #[test]
    fn now_reading_puts_the_most_recently_active_book_first_beyond_fifty() {
        let db = Database::open_in_memory().unwrap();
        let tracker = crate::ReadingTracker::new(&db);
        let repo = crate::BookRepository::new(&db);
        let mut last = None;
        for i in 0..60 {
            let book = toku_core::Book::new(format!("Reading {i:02}"));
            repo.create_book(&book).unwrap();
            tracker
                .start(
                    &book.id,
                    Some(chrono::Utc::now() - chrono::Duration::days(30)),
                )
                .unwrap();
            last = Some(book.id);
        }
        // The title that sorts last is the one read most recently.
        tracker
            .log_progress(&last.unwrap(), toku_core::ProgressType::Percent, 10, None)
            .unwrap();
        let now = now_reading(&db, 2026, 0).unwrap();
        assert_eq!(now.reading.len(), 50);
        assert_eq!(now.reading_total, 60);
        assert_eq!(now.reading[0].book.title, "Reading 59");
    }

    #[test]
    fn books_carry_their_catalogue_number_in_order_added() {
        let db = Database::open_in_memory().unwrap();
        let repo = crate::BookRepository::new(&db);
        let mut ids = Vec::new();
        for (i, title) in ["Zeta", "Alpha", "Mid"].iter().enumerate() {
            let mut book = toku_core::Book::new(*title);
            book.created_at =
                chrono::DateTime::from_timestamp(1_700_000_000 + i as i64, 0).unwrap();
            repo.create_book(&book).unwrap();
            ids.push(book.id);
        }
        let numbers = |db: &Database| -> Vec<(String, u32)> {
            query_books(db, &q(|_| {}))
                .unwrap()
                .books
                .into_iter()
                .map(|b| (b.title, b.catalog_number))
                .collect()
        };
        assert_eq!(
            numbers(&db),
            [("Alpha".into(), 2), ("Mid".into(), 3), ("Zeta".into(), 1)]
        );
        assert_eq!(book_detail(&db, &ids[2]).unwrap().book.catalog_number, 3);
        repo.delete_book(&ids[0]).unwrap();
        assert_eq!(numbers(&db), [("Alpha".into(), 1), ("Mid".into(), 2)]);
    }

    #[test]
    fn a_large_library_pages_quickly() {
        let db = Database::open_in_memory().unwrap();
        let repo = crate::BookRepository::new(&db);
        let tx = db.conn.unchecked_transaction().unwrap();
        for i in 0..5000 {
            let book = toku_core::Book::new(format!("Volume {i:04}"));
            repo.create_book(&book).unwrap();
        }
        tx.commit().unwrap();
        for query in [
            q(|q| q.text = Some("v".into())),
            q(|q| q.offset = 4900),
            q(|q| q.sort = BookSort::Author),
        ] {
            let start = std::time::Instant::now();
            let page = query_books(&db, &query).unwrap();
            assert!(!page.books.is_empty());
            assert!(
                start.elapsed() < std::time::Duration::from_millis(500),
                "{query:?}"
            );
        }
    }
}
