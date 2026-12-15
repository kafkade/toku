use std::collections::HashMap;
use std::path::Path;

use chrono::Utc;
use csv::ReaderBuilder;
use rusqlite::{Transaction, TransactionBehavior, params};
use toku_core::{
    Author, Book, BookFormat, ContributorRole, EntityType, Isbn, OpType, ReadingStatus,
};
use toku_db::{BookRepository, Database, SyncRepository, claim_isbn, live_isbn_owners};
use uuid::Uuid;

mod history;
#[cfg(test)]
mod history_tests;

use crate::ImportError;
use crate::common::{
    ImportObserver, ImportReport, MAX_REPORT_SAMPLES, RowOutcome, RowSummary, check_cancelled,
    count_csv_rows, emit_event, set_provenance,
};
use crate::goodreads_text::parse_goodreads_date;

/// Options for a Goodreads import.
pub struct GoodreadsImportOptions {
    pub dry_run: bool,
}

/// Import books from a Goodreads CSV export.
///
/// If an `observer` is provided, it will be called with progress events for
/// each row processed, enabling progress bars and live feedback.
///
/// A dry run performs the full import inside a transaction and then rolls it
/// back, so its report matches what a real import of the same file would do.
/// Like a real import, it holds SQLite's write lock (`BEGIN IMMEDIATE`) until it
/// finishes, so other writers on the same database wait or get `SQLITE_BUSY`.
/// Books whose Goodreads `Book Id` is already in the library are skipped
/// untouched, so re-importing never overwrites user edits (including tags the
/// user removed). So are rows whose ISBN belongs to a book already in the library
/// (added by hand or by lookup): that book is left as the user has it, and if it
/// has no Goodreads id it gets the row's (counted in `linked`), so later imports
/// recognize it by id. A row whose ISBNs point to two different books can't be
/// imported (reported in `error_details`). Rows without a `Book Id` are reported as errors and skipped,
/// because they could not be de-duplicated on a later import.
pub fn import_goodreads(
    db: &Database,
    csv_path: &Path,
    opts: &GoodreadsImportOptions,
    observer: Option<&mut dyn ImportObserver>,
) -> Result<ImportReport, ImportError> {
    check_cancelled(&observer)?;
    let total_rows = count_csv_rows(csv_path)?;
    import_goodreads_inner(db, csv_path, opts, observer, total_rows)
}

fn import_goodreads_inner(
    db: &Database,
    csv_path: &Path,
    opts: &GoodreadsImportOptions,
    mut observer: Option<&mut dyn ImportObserver>,
    total_rows: usize,
) -> Result<ImportReport, ImportError> {
    let repo = BookRepository::new(db);
    let mut report = ImportReport::default();

    let import_id = Uuid::now_v7().to_string();

    check_cancelled(&observer)?;
    // One transaction from the import log to commit. It rolls back when dropped,
    // so an error, cancellation, panic, or dry run leaves the library unchanged.
    let tx = Transaction::new_unchecked(&db.conn, TransactionBehavior::Immediate)?;

    // Create import log entry (rows will reference this via FK)
    db.conn.execute(
        "INSERT INTO import_logs (id, source, file_path, started_at, total_rows)
         VALUES (?1, 'goodreads', ?2, ?3, 0)",
        params![
            import_id,
            csv_path.to_string_lossy().to_string(),
            Utc::now().to_rfc3339()
        ],
    )?;

    import_rows(
        db,
        &repo,
        csv_path,
        &mut report,
        &import_id,
        &mut observer,
        total_rows,
    )?;

    check_cancelled(&observer)?;
    if opts.dry_run {
        drop(tx);
        return Ok(report);
    }

    db.conn.execute(
        "UPDATE import_logs SET finished_at = ?1, total_rows = ?2,
         imported = ?3, skipped = ?4, errors = ?5 WHERE id = ?6",
        params![
            Utc::now().to_rfc3339(),
            report.total_rows as i64,
            report.imported as i64,
            report.skipped as i64,
            report.errors as i64,
            import_id,
        ],
    )?;
    tx.commit()?;
    report.import_id = Some(import_id);
    Ok(report)
}

/// Goodreads values Toku couldn't import, counted so the preview can say exactly what will be
/// left behind.
#[derive(Default)]
struct UnimportedFields {
    /// Date Read values that aren't a `YYYY/MM/DD` date, or are in the future.
    unreadable_date_read: usize,
    /// The same for Date Added.
    unreadable_date_added: usize,
    invalid_rating: usize,
    invalid_isbn: usize,
}

impl UnimportedFields {
    fn into_warnings(self) -> Vec<String> {
        [
            (self.unreadable_date_read, "Date Read"),
            (self.unreadable_date_added, "Date Added"),
        ]
        .into_iter()
        .filter(|(n, _)| *n > 0)
        .map(|(n, field)| format!("{field} on {n} {} couldn't be read", books(n)))
        .chain((self.invalid_isbn > 0).then(|| {
            format!(
                "{} {} an ISBN that isn't valid; {} imported without it",
                self.invalid_isbn,
                if self.invalid_isbn == 1 {
                    "book has"
                } else {
                    "books have"
                },
                if self.invalid_isbn == 1 {
                    "it is"
                } else {
                    "they are"
                },
            )
        }))
        .chain((self.invalid_rating > 0).then(|| {
            format!(
                "{} {} an out-of-range rating that was ignored",
                self.invalid_rating,
                if self.invalid_rating == 1 {
                    "book has"
                } else {
                    "books have"
                }
            )
        }))
        .collect()
    }
}

fn books(n: usize) -> &'static str {
    if n == 1 { "book" } else { "books" }
}

fn import_rows(
    db: &Database,
    repo: &BookRepository,
    csv_path: &Path,
    report: &mut ImportReport,
    import_id: &str,
    observer: &mut Option<&mut dyn ImportObserver>,
    total_rows: usize,
) -> Result<(), ImportError> {
    let mut rdr = ReaderBuilder::new()
        .has_headers(true)
        .flexible(true)
        .from_path(csv_path)?;

    let headers = rdr.headers()?.clone();
    let col = |name: &str| -> Option<usize> { headers.iter().position(|h| h == name) };

    // Map expected Goodreads columns to positions
    let col_book_id = col("Book Id");
    let col_title = col("Title");
    let col_author = col("Author");
    let col_additional_authors = col("Additional Authors");
    let col_isbn = col("ISBN");
    let col_isbn13 = col("ISBN13");
    let col_rating = col("My Rating");
    let col_publisher = col("Publisher");
    let col_binding = col("Binding");
    let col_pages = col("Number of Pages");
    let col_year_pub = col("Year Published");
    let col_orig_year = col("Original Publication Year");
    let col_date_read = col("Date Read");
    let col_date_added = col("Date Added");
    let col_shelves = col("Bookshelves");
    let col_exclusive = col("Exclusive Shelf");
    let col_review = col("My Review");
    let col_read_count = col("Read Count");
    let col_private_notes = col("Private Notes");

    if col_title.is_none() {
        return Err(ImportError::Other(
            "CSV does not contain a 'Title' column — is this a Goodreads export?".to_string(),
        ));
    }
    if col_book_id.is_none() {
        return Err(ImportError::Other(
            "CSV does not contain a 'Book Id' column — is this a Goodreads library export?"
                .to_string(),
        ));
    }

    // Build a set of existing goodreads_ids for fast dedup
    let mut existing_gr_ids: HashMap<String, Uuid> = HashMap::new();
    {
        let mut stmt = db
            .conn
            .prepare("SELECT goodreads_id, id FROM books WHERE goodreads_id IS NOT NULL")?;
        let rows = stmt.query_map([], |row| {
            let gr_id: String = row.get(0)?;
            let id_str: String = row.get(1)?;
            Ok((gr_id, Uuid::parse_str(&id_str).unwrap_or_default()))
        })?;
        for row in rows.flatten() {
            existing_gr_ids.insert(row.0, row.1);
        }
    }

    let mut unimported = UnimportedFields::default();
    // Dates after today are mistakes, not history (judged by calendar day, UTC).
    let today = Utc::now().date_naive();

    for result in rdr.records() {
        check_cancelled(observer)?;
        report.total_rows += 1;

        let record = match result {
            Ok(r) => r,
            Err(e) => {
                let err_msg = format!("Row {}: CSV parse error: {e}", report.total_rows);
                report.errors += 1;
                if report.error_details.len() < MAX_REPORT_SAMPLES {
                    report.error_details.push(err_msg);
                }
                emit_event(
                    observer,
                    report.total_rows,
                    total_rows,
                    "",
                    "",
                    "",
                    RowOutcome::Error(format!("CSV parse error: {e}")),
                )?;
                continue;
            }
        };

        let get = |col: Option<usize>| -> Option<String> {
            col.and_then(|i| record.get(i))
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        };

        let title = match get(col_title) {
            Some(t) => t,
            None => {
                report.errors += 1;
                if report.error_details.len() < MAX_REPORT_SAMPLES {
                    report
                        .error_details
                        .push(format!("Row {}: missing title", report.total_rows));
                }
                emit_event(
                    observer,
                    report.total_rows,
                    total_rows,
                    "",
                    "",
                    "",
                    RowOutcome::Error("missing title".to_string()),
                )?;
                continue;
            }
        };

        let gr_id = get(col_book_id);
        let author_name = get(col_author).unwrap_or_default();
        let exclusive_shelf = get(col_exclusive);
        let status_str = exclusive_shelf
            .as_ref()
            .map(|s| map_shelf_to_status(s).as_str().to_string())
            .unwrap_or_else(|| "want-to-read".to_string());

        // Collect tags from the Bookshelves column
        let mut row_tags: Vec<String> = get(col_shelves)
            .map(|s| parse_shelves_as_tags(&s))
            .unwrap_or_default();

        // Non-standard exclusive shelves also become tags to avoid data loss
        if let Some(ref shelf) = exclusive_shelf
            && !is_standard_exclusive_shelf(shelf)
            && !shelf.is_empty()
        {
            let shelf_tag = shelf.trim().to_string();
            if !row_tags.iter().any(|t| t.eq_ignore_ascii_case(&shelf_tag)) {
                row_tags.push(shelf_tag);
            }
        }

        // Without a Goodreads id a later re-import could not recognise this book.
        let Some(gr_id) = gr_id else {
            report.errors += 1;
            if report.error_details.len() < MAX_REPORT_SAMPLES {
                report.error_details.push(format!(
                    "Row {}: \"{title}\" has no Goodreads Book Id",
                    report.total_rows
                ));
            }
            emit_event(
                observer,
                report.total_rows,
                total_rows,
                &title,
                &author_name,
                &status_str,
                RowOutcome::Error("missing Goodreads Book Id".to_string()),
            )?;
            continue;
        };

        // A read on a date Goodreads recorded (12:00 UTC that day, start unknown; ADR-018).
        let date_read = get(col_date_read).and_then(|v| {
            let parsed = parse_goodreads_date(&v, today);
            unimported.unreadable_date_read += usize::from(parsed.is_none());
            parsed
        });

        let date_added = get(col_date_added).and_then(|v| {
            let parsed = parse_goodreads_date(&v, today);
            unimported.unreadable_date_added += usize::from(parsed.is_none());
            parsed
        });
        let row_history = history::RowHistory {
            date_read,
            date_added,
            publisher: get(col_publisher),
            // Goodreads' count of reads; 0 (or anything else) means none recorded.
            read_count: get(col_read_count)
                .and_then(|n| n.parse::<i32>().ok())
                .filter(|n| *n >= 1),
            ..Default::default()
        }
        .with_texts(
            get(col_review).as_deref(),
            get(col_private_notes).as_deref(),
        );

        // Already in the library (from an earlier import or earlier in this file): fill in
        // only what it's missing (#293, fill-only), so user edits — including removed tags —
        // are preserved.
        if let Some(&existing) = existing_gr_ids.get(&gr_id) {
            let gained = history::fill_existing(db, &existing, &row_history)?;
            let outcome = report.matched(gained, &title, &author_name, &status_str);
            emit_event(
                observer,
                report.total_rows,
                total_rows,
                &title,
                &author_name,
                &status_str,
                outcome,
            )?;
            continue;
        }

        let (row_isbns, rejected_isbn) = row_isbns(get(col_isbn13), get(col_isbn));

        // Already in the library by ISBN (added by hand or by lookup, or by another row of this
        // file): skip it untouched too. A book without a Goodreads id gets this row's, so later
        // imports recognize it by id; nothing else about it changes. ISBNs that point to
        // different books are ambiguous: the row can't be imported rather than be guessed or
        // duplicated.
        let owners = live_isbn_owners(db, &row_isbns)?;
        if owners.len() > 1 {
            report.errors += 1;
            if report.error_details.len() < MAX_REPORT_SAMPLES {
                report.error_details.push(format!(
                    "Row {}: \"{title}\" — its ISBNs point to different books in your library",
                    report.total_rows
                ));
            }
            emit_event(
                observer,
                report.total_rows,
                total_rows,
                &title,
                &author_name,
                &status_str,
                RowOutcome::Error("ISBNs point to different books".to_string()),
            )?;
            continue;
        }
        if let [owner] = owners[..] {
            let linked = db.conn.execute(
                "UPDATE books SET goodreads_id = ?1 WHERE id = ?2 AND goodreads_id IS NULL",
                params![gr_id, owner.to_string()],
            )?;
            if linked > 0 {
                report.linked += 1;
                SyncRepository::new(db).emit_local_op(
                    EntityType::BookIdentifier,
                    owner,
                    OpType::Create,
                    Some(toku_db::identifier_op_fields("goodreads", &gr_id)),
                )?;
                existing_gr_ids.insert(gr_id, owner);
            }
            let gained = history::fill_existing(db, &owner, &row_history)?;
            let outcome = report.matched(gained, &title, &author_name, &status_str);
            emit_event(
                observer,
                report.total_rows,
                total_rows,
                &title,
                &author_name,
                &status_str,
                outcome,
            )?;
            continue;
        }

        // Build the book
        let mut book = Book::new(&title);
        // Status from Exclusive Shelf
        if let Some(shelf) = get(col_exclusive) {
            book.status = map_shelf_to_status(&shelf);
        }

        // Rating (Goodreads 1-5 → Toku 2-10; 0 means unrated). Anything else is
        // ignored with a warning instead of failing the whole import.
        if let Some(rating_str) = get(col_rating) {
            match rating_str.parse::<i32>() {
                Ok(0) => {}
                Ok(r @ 1..=5) => book.rating = Some(r * 2),
                _ => unimported.invalid_rating += 1,
            }
        }

        // Page count
        if let Some(pages_str) = get(col_pages) {
            book.page_count = pages_str.parse().ok();
        }

        // Publication date
        if let Some(year) = get(col_orig_year).or_else(|| get(col_year_pub)) {
            book.pub_date = Some(year);
        }

        // Format from Binding
        if let Some(binding) = get(col_binding) {
            book.format = map_binding_to_format(&binding);
        }

        book.publisher = row_history.publisher.clone();
        book.read_count = row_history.read_count;
        // Added when the reader added it on Goodreads (data-model.md Book.created_at).
        if let Some(added) = row_history.date_added {
            book.created_at = added;
        }

        // Insert book with goodreads_id
        db.conn.execute(
            "INSERT INTO books (id, title, subtitle, description, page_count, pub_date,
             language, format, duration_minutes, cover_hash, work_id, status, rating,
             created_at, updated_at, goodreads_id, publisher, read_count)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17,
                     ?18)",
            params![
                book.id.to_string(),
                book.title,
                book.subtitle,
                book.description,
                book.page_count,
                book.pub_date,
                book.language,
                book.format.as_str(),
                book.duration_minutes,
                book.cover_hash,
                book.work_id.map(|u| u.to_string()),
                book.status.as_str(),
                book.rating,
                book.created_at.to_rfc3339(),
                book.updated_at.to_rfc3339(),
                gr_id,
                book.publisher,
                book.read_count,
            ],
        )?;

        // Store ISBNs (taking over any still held by a deleted book, so later rows and imports
        // find this book by them).
        for isbn in &row_isbns {
            claim_isbn(db, isbn.as_str(), &book.id)?;
        }

        // Author
        if let Some(ref author_name) = get(col_author) {
            let a = Author::new(author_name.as_str());
            repo.add_book_author(&a, &book.id, ContributorRole::Author, 0)?;
        }

        // Additional authors
        if let Some(additional) = get(col_additional_authors) {
            for (i, name) in additional.split(',').enumerate() {
                let name = name.trim();
                if !name.is_empty() {
                    let a = Author::new(name);
                    repo.add_book_author(&a, &book.id, ContributorRole::Author, (i + 1) as i32)?;
                }
            }
        }

        // Tags from Bookshelves column (and non-standard exclusive shelves)
        for tag_name in &row_tags {
            repo.add_tag_to_book(&book.id, tag_name)?;
        }

        // Track import → book relationship
        db.conn.execute(
            "INSERT INTO import_books (import_id, book_id) VALUES (?1, ?2)",
            params![import_id, book.id.to_string()],
        )?;

        // Store provenance
        set_provenance(&db.conn, &book.id, "title", "goodreads_import")?;
        if book.rating.is_some() {
            set_provenance(&db.conn, &book.id, "rating", "goodreads_import")?;
        }
        if book.page_count.is_some() {
            set_provenance(&db.conn, &book.id, "page_count", "goodreads_import")?;
        }
        if book.pub_date.is_some() {
            set_provenance(&db.conn, &book.id, "pub_date", "goodreads_import")?;
        }
        if book.publisher.is_some() {
            set_provenance(&db.conn, &book.id, "publisher", "goodreads_import")?;
        }
        if book.read_count.is_some() {
            set_provenance(&db.conn, &book.id, "read_count", "goodreads_import")?;
        }
        if row_history.date_added.is_some() {
            set_provenance(&db.conn, &book.id, "created_at", "goodreads_import")?;
        }

        // Emit the Book Create sync op after provenance is written so the
        // importer's `source` labels survive (emit only advances `sync_hlc`).
        // Runs inside the importer's transaction; no-op without a device.
        let sync = SyncRepository::new(db);
        sync.emit_local_op(
            EntityType::Book,
            book.id,
            OpType::Create,
            Some(toku_db::book_op_fields(&book)),
        )?;
        // The Goodreads id travels too, so importing the file on another device recognizes
        // the book.
        sync.emit_local_op(
            EntityType::BookIdentifier,
            book.id,
            OpType::Create,
            Some(toku_db::identifier_op_fields("goodreads", &gr_id)),
        )?;

        history::add_new(db, &book.id, &row_history)?;

        existing_gr_ids.insert(gr_id, book.id);

        unimported.invalid_isbn += usize::from(rejected_isbn);

        let book_status = book.status.as_str().to_string();
        report.imported += 1;
        *report.status_counts.entry(book_status.clone()).or_insert(0) += 1;
        if report.imported_samples.len() < MAX_REPORT_SAMPLES {
            report.imported_samples.push(RowSummary {
                title: title.clone(),
                author: author_name.clone(),
                status: book_status.clone(),
            });
        }

        emit_event(
            observer,
            report.total_rows,
            total_rows,
            &title,
            &author_name,
            &book_status,
            RowOutcome::Imported,
        )?;
    }

    report.warnings.extend(unimported.into_warnings());
    Ok(())
}

/// The valid ISBNs of a row (ISBN13 column first), without duplicates, and whether a non-empty
/// field wasn't one. Only the Goodreads `="…"` wrapper is removed; anything else that isn't an
/// ISBN is left out rather than guessed.
fn row_isbns(isbn13: Option<String>, isbn: Option<String>) -> (Vec<Isbn>, bool) {
    let mut out: Vec<Isbn> = Vec::new();
    let mut rejected = false;
    for raw in [isbn13, isbn].into_iter().flatten() {
        let cleaned = clean_isbn(&raw);
        if cleaned.is_empty() {
            continue;
        }
        match Isbn::parse_strict(&cleaned) {
            Ok(parsed) => {
                if !out.iter().any(|i| i.as_str() == parsed.as_str()) {
                    out.push(parsed);
                }
            }
            Err(_) => rejected = true,
        }
    }
    (out, rejected)
}

/// Undo an import by removing all books added by it.
///
/// Goodreads ids the import recorded on books already in the library stay. An ISBN the
/// import took over from a deleted book is removed with the imported book rather than given
/// back (the deleted book keeps no ISBN), as with adding a book; only the CLI offers undo.
pub fn undo_import(db: &Database, import_id: &str) -> Result<usize, ImportError> {
    let count: i64 = db.conn.query_row(
        "SELECT COUNT(*) FROM import_books WHERE import_id = ?1",
        params![import_id],
        |row| row.get(0),
    )?;

    // Notes and reviews don't cascade with their book (`notes.book_id` and `reviews.book_id`
    // have no ON DELETE), so they go first; sessions and other children cascade.
    for table in ["notes", "reviews"] {
        db.conn.execute(
            &format!(
                "DELETE FROM {table} WHERE book_id IN
                 (SELECT book_id FROM import_books WHERE import_id = ?1)"
            ),
            params![import_id],
        )?;
    }
    db.conn.execute(
        "DELETE FROM books WHERE id IN (SELECT book_id FROM import_books WHERE import_id = ?1)",
        params![import_id],
    )?;

    db.conn
        .execute("DELETE FROM import_logs WHERE id = ?1", params![import_id])?;

    Ok(count as usize)
}

fn map_shelf_to_status(shelf: &str) -> ReadingStatus {
    match shelf.to_lowercase().as_str() {
        "read" => ReadingStatus::Read,
        "currently-reading" => ReadingStatus::Reading,
        "to-read" => ReadingStatus::WantToRead,
        _ => ReadingStatus::WantToRead,
    }
}

/// Returns true if this exclusive shelf is a standard Goodreads status shelf.
fn is_standard_exclusive_shelf(shelf: &str) -> bool {
    matches!(
        shelf.to_lowercase().as_str(),
        "read" | "currently-reading" | "to-read"
    )
}

/// Parse the comma-separated `Bookshelves` column into trimmed tag names.
/// Filters out empty entries.
fn parse_shelves_as_tags(shelves_raw: &str) -> Vec<String> {
    shelves_raw
        .split(',')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn map_binding_to_format(binding: &str) -> BookFormat {
    match binding.to_lowercase().as_str() {
        "kindle edition" | "ebook" => BookFormat::Ebook,
        "audiobook" | "audio cd" | "audible audio" => BookFormat::Audiobook,
        _ => BookFormat::Physical,
    }
}

/// Strip the ="..." quoting that Goodreads uses for ISBN fields.
/// Remove surrounding whitespace and Goodreads' `="…"` wrapper (only as a whole).
fn clean_isbn(raw: &str) -> String {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix("=\"")
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(trimmed)
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_test_csv(dir: &Path) -> std::path::PathBuf {
        let path = dir.join("goodreads_export.csv");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "Book Id,Title,Author,Author l-f,Additional Authors,ISBN,ISBN13,My Rating,Average Rating,Publisher,Binding,Number of Pages,Year Published,Original Publication Year,Date Read,Date Added,Bookshelves,Bookshelves with positions,Exclusive Shelf,My Review,Spoiler,Private Notes,Read Count,Owned Copies").unwrap();
        writeln!(f, r#"3,Dune,Frank Herbert,"Herbert, Frank",,="0441172717",="9780441172719",5,4.25,Ace,Paperback,896,2005,1965,2024/03/15,2023/01/10,"sci-fi, classics","sci-fi (#1), classics (#2)",read,"Amazing book about desert planets",,,1,1"#).unwrap();
        writeln!(f, r#"6,Neuromancer,William Gibson,"Gibson, William",,="0441569595",="9780441569595",4,3.89,Ace,Kindle Edition,271,2000,1984,,2024/02/20,cyberpunk,,to-read,,,,0,0"#).unwrap();
        writeln!(f, r#"100,Project Hail Mary,Andy Weir,"Weir, Andy",,="0593135202",="9780593135204",0,4.52,Ballantine Books,Hardcover,496,2021,2021,2024/06/01,2024/05/01,,,currently-reading,,,,0,0"#).unwrap();
        path
    }

    #[test]
    fn import_goodreads_basic() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();

        let report = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();

        assert_eq!(report.total_rows, 3);
        assert_eq!(report.imported, 3);
        assert_eq!(report.skipped, 0);
        assert_eq!(report.errors, 0);

        let repo = BookRepository::new(&db);
        let books = repo.list_books().unwrap();
        assert_eq!(books.len(), 3);

        // Check Dune
        let dune = books.iter().find(|b| b.title == "Dune").unwrap();
        assert_eq!(dune.status, ReadingStatus::Read);
        assert_eq!(dune.rating, Some(10)); // 5 * 2
        assert_eq!(dune.page_count, Some(896));
        assert_eq!(dune.format, BookFormat::Physical);

        // Check Neuromancer is ebook
        let neuro = books.iter().find(|b| b.title == "Neuromancer").unwrap();
        assert_eq!(neuro.status, ReadingStatus::WantToRead);
        assert_eq!(neuro.format, BookFormat::Ebook);
        assert_eq!(neuro.rating, Some(8)); // Goodreads 4 * 2 = 8

        // Check currently-reading
        let phm = books
            .iter()
            .find(|b| b.title == "Project Hail Mary")
            .unwrap();
        assert_eq!(phm.status, ReadingStatus::Reading);

        // Verify tags from Bookshelves column
        let dune_tags = repo.get_book_tags(&dune.id).unwrap();
        let dune_tag_names: Vec<&str> = dune_tags.iter().map(|t| t.name.as_str()).collect();
        assert!(dune_tag_names.contains(&"sci-fi"));
        assert!(dune_tag_names.contains(&"classics"));

        let neuro_tags = repo.get_book_tags(&neuro.id).unwrap();
        let neuro_tag_names: Vec<&str> = neuro_tags.iter().map(|t| t.name.as_str()).collect();
        assert!(neuro_tag_names.contains(&"cyberpunk"));

        // Project Hail Mary has no shelves → no tags
        let phm_tags = repo.get_book_tags(&phm.id).unwrap();
        assert!(phm_tags.is_empty());
    }

    #[test]
    fn import_goodreads_idempotent() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();

        let r1 = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();
        assert_eq!(r1.imported, 3);

        let r2 = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();
        assert_eq!(r2.imported, 0);
        assert_eq!(r2.updated, 0);
        assert_eq!(r2.skipped, 3);

        let repo = BookRepository::new(&db);
        assert_eq!(repo.list_books().unwrap().len(), 3);
    }

    #[test]
    fn import_goodreads_dry_run() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();

        let report = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: true },
            None,
        )
        .unwrap();
        assert_eq!(report.imported, 3);

        let repo = BookRepository::new(&db);
        assert_eq!(repo.list_books().unwrap().len(), 0); // Nothing written
    }

    #[test]
    fn import_goodreads_undo() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();

        let report = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();
        assert_eq!(report.imported, 3);
        let import_id = report.import_id.unwrap();

        let repo = BookRepository::new(&db);
        assert_eq!(repo.list_books().unwrap().len(), 3);
        assert_eq!(count(&db, "reviews"), 1, "the import kept a review");
        let first = repo.list_books().unwrap()[0].id;
        toku_db::insert_note(&db, &Uuid::now_v7(), &first, "A note.").unwrap();

        let undone = undo_import(&db, &import_id).unwrap();
        assert_eq!(undone, 3);
        assert_eq!(repo.list_books().unwrap().len(), 0);
        assert_eq!(count(&db, "reviews"), 0);
        assert_eq!(count(&db, "notes"), 0);
        assert_eq!(count(&db, "reading_sessions"), 0);
    }

    #[test]
    fn import_goodreads_authors() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();

        import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();

        let repo = BookRepository::new(&db);
        let books = repo.list_books().unwrap();
        let dune = books.iter().find(|b| b.title == "Dune").unwrap();
        let authors = repo.get_book_authors(&dune.id).unwrap();
        assert_eq!(authors.len(), 1);
        assert_eq!(authors[0].0.name, "Frank Herbert");
    }

    #[test]
    fn isbn_cleaning() {
        assert_eq!(clean_isbn(r#"="0441172717""#), "0441172717");
        assert_eq!(clean_isbn(r#"="9780441172719""#), "9780441172719");
        assert_eq!(clean_isbn("  9780441172719  "), "9780441172719");
    }

    #[test]
    fn import_goodreads_reimport_keeps_user_edits() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();
        let commit = GoodreadsImportOptions { dry_run: false };

        import_goodreads(&db, &csv_path, &commit, None).unwrap();

        // The user edits Dune: removes a tag and changes the rating.
        let repo = BookRepository::new(&db);
        let dune = repo.find_book_by_title("Dune").unwrap().unwrap();
        repo.remove_tag_from_book(&dune.id, "classics").unwrap();
        repo.update_book_rating(&dune.id, 6).unwrap();

        let sync = SyncRepository::new(&db);
        sync.get_or_create_device("test-device").unwrap();
        let ops_before = sync.count_unpushed_ops().unwrap();

        let r2 = import_goodreads(&db, &csv_path, &commit, None).unwrap();
        assert_eq!((r2.imported, r2.updated, r2.skipped), (0, 0, 3));

        let tags: Vec<String> = repo
            .get_book_tags(&dune.id)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(tags, vec!["sci-fi".to_string()]);
        assert_eq!(repo.get_book(&dune.id).unwrap().rating, Some(6));
        assert_eq!(
            sync.count_unpushed_ops().unwrap(),
            ops_before,
            "re-import must not emit sync ops"
        );
    }

    #[test]
    fn metadata_edited_in_the_app_survives_a_reimport() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();
        let commit = GoodreadsImportOptions { dry_run: false };
        import_goodreads(&db, &csv_path, &commit, None).unwrap();

        let repo = BookRepository::new(&db);
        let dune = repo.find_book_by_title("Dune").unwrap().unwrap();
        let edit = toku_db::BookEdit {
            title: Some("Dune (Deluxe)".to_string()),
            page_count: Some(Some(900)),
            authors: Some(vec![
                toku_db::ContributorEdit {
                    name: "Frank Herbert".to_string(),
                    role: None,
                },
                toku_db::ContributorEdit {
                    name: "Brian Herbert".to_string(),
                    role: Some("editor".to_string()),
                },
            ]),
            ..Default::default()
        };
        toku_db::update_book_metadata(&db, &dune.id, &edit).unwrap();
        toku_db::set_book_tags(&db, &dune.id, &["desert".to_string()]).unwrap();

        let again = import_goodreads(&db, &csv_path, &commit, None).unwrap();
        assert_eq!((again.imported, again.skipped), (0, 3));
        let book = repo.get_book(&dune.id).unwrap();
        assert_eq!(book.title, "Dune (Deluxe)");
        assert_eq!(book.page_count, Some(900));
        assert_eq!(repo.get_book_authors(&dune.id).unwrap().len(), 2);
        let tags: Vec<String> = repo
            .get_book_tags(&dune.id)
            .unwrap()
            .into_iter()
            .map(|t| t.name)
            .collect();
        assert_eq!(tags, ["desert"]);
        let source: (String, bool) = db
            .conn
            .query_row(
                "SELECT source, is_user_override FROM metadata_provenance
                 WHERE book_id = ?1 AND field_name = 'title'",
                [dune.id.to_string()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!(source, ("user".to_string(), true));
    }

    #[test]
    fn import_goodreads_nonstandard_exclusive_shelf_becomes_tag() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = tmp.path().join("custom_shelf.csv");
        let mut f = std::fs::File::create(&csv_path).unwrap();
        writeln!(f, "Book Id,Title,Author,Author l-f,Additional Authors,ISBN,ISBN13,My Rating,Average Rating,Publisher,Binding,Number of Pages,Year Published,Original Publication Year,Date Read,Date Added,Bookshelves,Bookshelves with positions,Exclusive Shelf,My Review,Spoiler,Private Notes,Read Count,Owned Copies").unwrap();
        // Custom exclusive shelf "favorites" — not a standard status
        writeln!(f, r#"42,The Hobbit,J.R.R. Tolkien,"Tolkien, J.R.R.",,="0547928229",="9780547928227",5,4.28,HMH,Paperback,300,2012,1937,,2024/01/01,"fantasy","fantasy (#1)",favorites,,,,1,0"#).unwrap();

        let db = Database::open_in_memory().unwrap();
        let report = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();
        assert_eq!(report.imported, 1);

        let repo = BookRepository::new(&db);
        let books = repo.list_books().unwrap();
        let hobbit = books.iter().find(|b| b.title == "The Hobbit").unwrap();
        // Maps to WantToRead as default for unknown exclusive shelf
        assert_eq!(hobbit.status, ReadingStatus::WantToRead);

        let tags = repo.get_book_tags(&hobbit.id).unwrap();
        let tag_names: Vec<&str> = tags.iter().map(|t| t.name.as_str()).collect();
        // "fantasy" from Bookshelves + "favorites" from non-standard exclusive shelf
        assert!(tag_names.contains(&"fantasy"));
        assert!(tag_names.contains(&"favorites"));
    }

    #[test]
    fn import_goodreads_dry_run_duplicate_with_shelves() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();

        // First real import
        import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();

        // Dry-run re-import
        let r2 = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: true },
            None,
        )
        .unwrap();
        assert_eq!(r2.updated, 0);
        assert_eq!(r2.skipped, 3);
        assert_eq!(r2.imported, 0);
    }

    fn count(db: &Database, table: &str) -> i64 {
        db.conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    const HEADER: &str = "Book Id,Title,Author,My Rating,Exclusive Shelf,Bookshelves";

    fn write_csv(dir: &Path, rows: &[&str]) -> std::path::PathBuf {
        let path = dir.join("rows.csv");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "{HEADER}").unwrap();
        for row in rows {
            writeln!(f, "{row}").unwrap();
        }
        path
    }

    #[test]
    fn dry_run_matches_commit_and_writes_nothing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv = write_csv(
            tmp.path(),
            &[
                "1,Dune,Frank Herbert,5,read,sci-fi",
                "1,Dune (duplicate row),Frank Herbert,5,read,",
                "2,Bad Rating,Someone,7,to-read,",
                ",No Id,Nobody,0,to-read,",
            ],
        );
        let db = Database::open_in_memory().unwrap();
        SyncRepository::new(&db)
            .get_or_create_device("test-device")
            .unwrap();
        let ops_before = SyncRepository::new(&db).count_unpushed_ops().unwrap();

        let preview =
            import_goodreads(&db, &csv, &GoodreadsImportOptions { dry_run: true }, None).unwrap();
        assert_eq!(count(&db, "books"), 0);
        assert_eq!(count(&db, "import_logs"), 0);
        assert_eq!(count(&db, "book_tags"), 0);
        assert_eq!(
            SyncRepository::new(&db).count_unpushed_ops().unwrap(),
            ops_before
        );
        assert!(preview.import_id.is_none());

        let real =
            import_goodreads(&db, &csv, &GoodreadsImportOptions { dry_run: false }, None).unwrap();
        let counts = |r: &ImportReport| (r.imported, r.skipped, r.updated, r.errors);
        assert_eq!(counts(&preview), counts(&real));
        assert_eq!(counts(&real), (2, 1, 0, 1));
        assert_eq!(preview.warnings, real.warnings);
        assert!(
            real.warnings
                .iter()
                .any(|w| w.contains("out-of-range rating")),
            "{:?}",
            real.warnings
        );
        assert!(real.error_details[0].contains("no Goodreads Book Id"));
        assert_eq!(count(&db, "books"), 2);
    }

    /// The import keeps every Goodreads column it reads (#293): the only warnings left are
    /// for values it can't read, counted exactly (FR-010).
    #[test]
    fn warnings_name_only_unreadable_dates() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();
        let report = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: true },
            None,
        )
        .unwrap();
        assert!(report.warnings.is_empty(), "{:?}", report.warnings);

        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/goodreads/export.csv");
        let report = import_goodreads(
            &db,
            &fixture,
            &GoodreadsImportOptions { dry_run: true },
            None,
        )
        .unwrap();
        assert_eq!(report.warnings, ["Date Added on 1 book couldn't be read"]);
    }

    #[test]
    fn csv_without_book_id_column_is_rejected_up_front() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("no_id.csv");
        std::fs::write(&path, "Title,Author\nDune,Frank Herbert\n").unwrap();
        let db = Database::open_in_memory().unwrap();
        let err = import_goodreads(&db, &path, &GoodreadsImportOptions { dry_run: true }, None)
            .unwrap_err();
        assert!(err.to_string().contains("Book Id"), "{err}");
        assert_eq!(count(&db, "import_logs"), 0);
    }

    /// Cancels once `after` rows have been processed.
    struct CancelAfter {
        after: usize,
        seen: usize,
    }

    impl ImportObserver for CancelAfter {
        fn on_event(&mut self, _event: &crate::ImportEvent) -> Result<(), ImportError> {
            self.seen += 1;
            Ok(())
        }
        fn is_cancelled(&self) -> bool {
            self.seen >= self.after
        }
    }

    #[test]
    fn cancelling_mid_import_rolls_everything_back() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();
        SyncRepository::new(&db)
            .get_or_create_device("test-device")
            .unwrap();
        let ops_before = SyncRepository::new(&db).count_unpushed_ops().unwrap();

        let mut observer = CancelAfter { after: 2, seen: 0 };
        let result = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            Some(&mut observer),
        );
        assert!(matches!(result, Err(ImportError::Cancelled)));
        assert_eq!(observer.seen, 2, "stopped right after the second row");
        for table in ["books", "book_tags", "import_logs", "import_books"] {
            assert_eq!(count(&db, table), 0, "{table} not rolled back");
        }
        assert_eq!(
            SyncRepository::new(&db).count_unpushed_ops().unwrap(),
            ops_before
        );

        // The connection is left usable: a later import commits normally.
        let report = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();
        assert_eq!(report.imported, 3);
    }

    #[test]
    fn cancelled_before_start_touches_nothing() {
        let tmp = tempfile::TempDir::new().unwrap();
        let csv_path = write_test_csv(tmp.path());
        let db = Database::open_in_memory().unwrap();
        let mut observer = CancelAfter { after: 0, seen: 0 };
        let result = import_goodreads(
            &db,
            &csv_path,
            &GoodreadsImportOptions { dry_run: false },
            Some(&mut observer),
        );
        assert!(matches!(result, Err(ImportError::Cancelled)));
        assert_eq!(observer.seen, 0);
        assert_eq!(count(&db, "import_logs"), 0);
    }

    #[test]
    fn import_fixture_file_all_edge_cases() {
        let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/goodreads/export.csv");
        assert!(fixture.exists(), "fixture file missing: {fixture:?}");

        let db = Database::open_in_memory().unwrap();
        let report = import_goodreads(
            &db,
            &fixture,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();

        assert_eq!(report.total_rows, 8);
        assert_eq!(report.imported, 8);
        assert_eq!(report.errors, 0);

        let repo = BookRepository::new(&db);
        let books = repo.list_books().unwrap();
        assert_eq!(books.len(), 8);

        // Comma in title: Good Omens
        let good_omens = books
            .iter()
            .find(|b| b.title.starts_with("Good Omens"))
            .unwrap();
        assert_eq!(good_omens.status, ReadingStatus::Read);
        assert_eq!(good_omens.rating, Some(10));
        // Multiple authors
        let go_authors = repo.get_book_authors(&good_omens.id).unwrap();
        assert_eq!(go_authors.len(), 2);
        assert_eq!(go_authors[0].0.name, "Neil Gaiman");
        assert_eq!(go_authors[1].0.name, "Terry Pratchett");

        // No ISBN: Untitled Manuscript
        let untitled = books
            .iter()
            .find(|b| b.title == "Untitled Manuscript")
            .unwrap();
        assert_eq!(untitled.status, ReadingStatus::WantToRead);
        assert_eq!(untitled.rating, None); // 0 → unrated
        assert_eq!(untitled.page_count, None);
        let untitled_isbns = repo.get_book_isbns(&untitled.id).unwrap();
        assert!(untitled_isbns.is_empty());

        // Negative year (BCE): The Art of War
        let art_of_war = books.iter().find(|b| b.title == "The Art of War").unwrap();
        assert_eq!(art_of_war.pub_date.as_deref(), Some("-500"));
        assert_eq!(art_of_war.format, BookFormat::Audiobook);
        // 3 authors total (Sun Tzu + 2 additional)
        let aow_authors = repo.get_book_authors(&art_of_war.id).unwrap();
        assert_eq!(aow_authors.len(), 3);

        // Non-ASCII: Gödel's Proof
        let godel = books.iter().find(|b| b.title.contains("del")).unwrap();
        assert!(godel.title.contains('ö'));
        assert_eq!(godel.rating, Some(8)); // 4 * 2

        // Non-standard exclusive shelf: favorites → tag
        let myor = books
            .iter()
            .find(|b| b.title.starts_with("My Year"))
            .unwrap();
        assert_eq!(myor.status, ReadingStatus::WantToRead);
        assert_eq!(myor.format, BookFormat::Ebook);
        let myor_tags = repo.get_book_tags(&myor.id).unwrap();
        let myor_tag_names: Vec<&str> = myor_tags.iter().map(|t| t.name.as_str()).collect();
        assert!(myor_tag_names.contains(&"favorites"));

        // Idempotent re-import
        let r2 = import_goodreads(
            &db,
            &fixture,
            &GoodreadsImportOptions { dry_run: false },
            None,
        )
        .unwrap();
        assert_eq!(r2.imported, 0);
        assert_eq!(repo.list_books().unwrap().len(), 8);
    }

    // ── Rows already in the library by ISBN ─────────────────────────────

    const ISBN_HEADER: &str =
        "Book Id,Title,Author,ISBN,ISBN13,My Rating,Exclusive Shelf,Bookshelves";

    fn write_isbn_csv(dir: &Path, rows: &[&str]) -> std::path::PathBuf {
        let path = dir.join("isbn_rows.csv");
        let mut f = std::fs::File::create(&path).unwrap();
        writeln!(f, "{ISBN_HEADER}").unwrap();
        for row in rows {
            writeln!(f, "{row}").unwrap();
        }
        path
    }

    /// A book the user added by hand (R-04/R-05), with these ISBNs and a 3-star rating.
    fn add_by_hand(db: &Database, title: &str, isbns: &[&str]) -> Uuid {
        let outcome = toku_db::add_book_full(
            db,
            &toku_db::NewBook {
                title: title.to_string(),
                authors: vec!["Someone".to_string()],
                isbns: isbns.iter().map(|s| s.to_string()).collect(),
                ..Default::default()
            },
        )
        .unwrap();
        BookRepository::new(db)
            .update_book_rating(&outcome.book_id, 6)
            .unwrap();
        outcome.book_id
    }

    fn goodreads_id(db: &Database, id: &Uuid) -> Option<String> {
        db.conn
            .query_row(
                "SELECT goodreads_id FROM books WHERE id = ?1",
                [id.to_string()],
                |r| r.get(0),
            )
            .unwrap()
    }

    fn live_books(db: &Database) -> usize {
        BookRepository::new(db).list_books().unwrap().len()
    }

    fn import(db: &Database, csv: &Path, dry_run: bool) -> ImportReport {
        import_goodreads(db, csv, &GoodreadsImportOptions { dry_run }, None).unwrap()
    }

    #[test]
    fn a_book_added_by_isbn_is_recognized_and_left_as_the_user_has_it() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let dune = add_by_hand(&db, "Dune (my copy)", &["9780441172719"]);
        let sync = SyncRepository::new(&db);
        sync.get_or_create_device("test-device").unwrap();
        let ops_before = sync.count_unpushed_ops().unwrap();
        // Goodreads has it with other data, its ISBN-10, and its ISBN-13.
        let csv = write_isbn_csv(
            tmp.path(),
            &[
                r#"3,Dune,Frank Herbert,="0441172717",="9780441172719",5,read,classics"#,
                r#"6,Neuromancer,William Gibson,,="9780441569595",4,to-read,"#,
            ],
        );

        let preview = import(&db, &csv, true);
        assert_eq!(
            (preview.imported, preview.skipped, preview.linked),
            (1, 1, 1)
        );
        assert_eq!(goodreads_id(&db, &dune), None, "a preview writes nothing");

        let report = import(&db, &csv, false);
        assert_eq!((report.imported, report.skipped, report.linked), (1, 1, 1));
        assert_eq!(live_books(&db), 2, "no second Dune");
        assert_eq!(goodreads_id(&db, &dune).as_deref(), Some("3"));
        let repo = BookRepository::new(&db);
        let book = repo.get_book(&dune).unwrap();
        assert_eq!(book.title, "Dune (my copy)");
        assert_eq!(book.rating, Some(6));
        assert_eq!(book.status, ReadingStatus::WantToRead);
        assert!(repo.get_book_tags(&dune).unwrap().is_empty());
        // Neuromancer with its author, ISBN, and Goodreads id; and Dune's Goodreads id only.
        let ops: Vec<(String, String)> = sync
            .get_unpushed_ops()
            .unwrap()
            .into_iter()
            .skip(ops_before as usize)
            .map(|o| (o.entity_type.as_str().to_string(), o.entity_id.to_string()))
            .collect();
        let neuromancer = repo.find_book_by_title("Neuromancer").unwrap().unwrap().id;
        let of = |id: Uuid| -> Vec<&str> {
            let mut kinds: Vec<&str> = ops
                .iter()
                .filter(|(_, e)| *e == id.to_string())
                .map(|(k, _)| k.as_str())
                .collect();
            kinds.sort();
            kinds
        };
        assert_eq!(of(dune), vec!["book_identifier"]);
        assert_eq!(
            of(neuromancer),
            vec!["book", "book_author", "book_identifier", "book_identifier"]
        );
        assert_eq!(ops.len(), 5);

        // Later imports recognize it by id, even without the ISBN columns.
        let again = import(&db, &csv, false);
        assert_eq!((again.imported, again.skipped, again.linked), (0, 2, 0));
        let no_isbn = write_csv(tmp.path(), &["3,Dune,Frank Herbert,5,read,classics"]);
        let by_id = import(&db, &no_isbn, false);
        assert_eq!((by_id.imported, by_id.skipped), (0, 1));
        assert_eq!(live_books(&db), 2);
    }

    #[test]
    fn a_file_with_only_matches_can_be_committed_and_then_has_nothing_to_do() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let dune = add_by_hand(&db, "Dune", &["0441172717"]);
        let csv = write_isbn_csv(
            tmp.path(),
            &[r#"3,Dune,Frank Herbert,,="9780441172719",5,read,"#],
        );

        let preview = import(&db, &csv, true);
        assert_eq!(
            (preview.imported, preview.updated, preview.linked),
            (0, 0, 1)
        );
        import(&db, &csv, false);
        assert_eq!(goodreads_id(&db, &dune).as_deref(), Some("3"));
        assert_eq!(import(&db, &csv, true).linked, 0);
    }

    #[test]
    fn a_book_with_another_goodreads_id_is_matched_but_not_relinked() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let first = write_isbn_csv(
            tmp.path(),
            &[r#"3,Dune,Frank Herbert,,="9780441172719",5,read,"#],
        );
        import(&db, &first, false);
        // Another Goodreads entry for the same edition, and the same edition twice in one file.
        let second = write_isbn_csv(
            tmp.path(),
            &[
                r#"300,Dune (again),Frank Herbert,,="9780441172719",4,read,"#,
                r#"301,Dune (and again),Frank Herbert,="0441172717",,4,read,"#,
            ],
        );
        let report = import(&db, &second, false);
        assert_eq!((report.imported, report.skipped, report.linked), (0, 2, 0));
        assert_eq!(live_books(&db), 1);
        let dune = BookRepository::new(&db)
            .find_book_by_title("Dune")
            .unwrap()
            .unwrap();
        assert_eq!(goodreads_id(&db, &dune.id).as_deref(), Some("3"));
    }

    #[test]
    fn isbns_pointing_to_two_books_cannot_be_imported() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        // Stored as given, each form on a different book (only possible from older data).
        let a = add_by_hand(&db, "Copy A", &[]);
        let b = add_by_hand(&db, "Copy B", &[]);
        let repo = BookRepository::new(&db);
        repo.add_isbn("0441172717", &a).unwrap();
        repo.add_isbn("9780441172719", &b).unwrap();
        // The ISBN-13 column alone resolves to both books through its ISBN-10 form.
        let csv = write_isbn_csv(
            tmp.path(),
            &[r#"3,Dune,Frank Herbert,,="9780441172719",5,read,"#],
        );
        let report = import(&db, &csv, false);
        assert_eq!(
            (
                report.imported,
                report.skipped,
                report.linked,
                report.errors
            ),
            (0, 0, 0, 1)
        );
        assert!(
            report.error_details[0].contains("point to different books"),
            "{:?}",
            report.error_details
        );
        assert_eq!(live_books(&db), 2);
        assert_eq!(goodreads_id(&db, &a), None);
        assert_eq!(goodreads_id(&db, &b), None);
    }

    #[test]
    fn an_isbn_held_by_a_deleted_book_moves_to_the_imported_one() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let deleted = add_by_hand(&db, "Old Dune", &["9780441172719"]);
        BookRepository::new(&db).delete_book(&deleted).unwrap();
        // Two Goodreads entries share the ISBN; the first is imported, the second recognized.
        let csv = write_isbn_csv(
            tmp.path(),
            &[
                r#"3,Dune,Frank Herbert,,="9780441172719",5,read,"#,
                r#"300,Dune (again),Frank Herbert,,="9780441172719",4,read,"#,
            ],
        );
        let first = import(&db, &csv, false);
        assert_eq!((first.imported, first.skipped), (1, 1));
        let again = import(&db, &csv, false);
        assert_eq!(
            (again.imported, again.skipped),
            (0, 2),
            "stable on re-import"
        );
        assert_eq!(live_books(&db), 1);
        let repo = BookRepository::new(&db);
        let dune = repo.find_book_by_title("Dune").unwrap().unwrap();
        assert_eq!(
            repo.get_book_isbns(&dune.id).unwrap(),
            vec!["9780441172719"]
        );
    }

    #[test]
    fn a_goodreads_id_held_by_a_deleted_book_wins_over_an_isbn_match() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let csv = write_isbn_csv(
            tmp.path(),
            &[r#"3,Dune,Frank Herbert,,="9780441172719",5,read,"#],
        );
        import(&db, &csv, false);
        let repo = BookRepository::new(&db);
        let imported = repo.find_book_by_title("Dune").unwrap().unwrap();
        repo.delete_book(&imported.id).unwrap();
        let mine = add_by_hand(&db, "My Dune", &["9780441172719"]);

        let report = import(&db, &csv, false);
        assert_eq!((report.imported, report.skipped, report.linked), (0, 1, 0));
        assert_eq!(goodreads_id(&db, &mine), None);
    }

    #[test]
    fn malformed_isbns_neither_match_nor_are_stored() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let dune = add_by_hand(&db, "Dune", &["9780441172719"]);
        let csv = write_isbn_csv(
            tmp.path(),
            &[
                r#"3,Dune,Frank Herbert,,x9780441172719,5,read,"#,
                r#"4,Also Dune,Frank Herbert,,Order 9780441172719,5,read,"#,
                r#"6,Dune Again,Frank Herbert,,9780441172719=,5,read,"#,
                r#"7,Dune Once More,Frank Herbert,,"""9780441172719",5,read,"#,
                // A valid EAN-13 that isn't an ISBN (no 978/979 prefix).
                r#"8,Boxed Set,Someone,,="4006381333931",3,read,"#,
                r#"5,Ten Digits,Someone,080442957x,,3,read,"#,
            ],
        );
        let report = import(&db, &csv, false);
        assert_eq!((report.imported, report.linked), (6, 0));
        assert_eq!(goodreads_id(&db, &dune), None);
        assert!(
            report
                .warnings
                .iter()
                .any(|w| w.starts_with("5 books have an ISBN that isn't valid")),
            "{:?}",
            report.warnings
        );
        let repo = BookRepository::new(&db);
        for title in ["Also Dune", "Dune Again", "Dune Once More", "Boxed Set"] {
            let book = repo.find_book_by_title(title).unwrap().unwrap();
            assert!(repo.get_book_isbns(&book.id).unwrap().is_empty(), "{title}");
        }
        let ten = repo.find_book_by_title("Ten Digits").unwrap().unwrap();
        assert_eq!(repo.get_book_isbns(&ten.id).unwrap(), vec!["080442957X"]);
    }

    #[test]
    fn undo_keeps_recorded_goodreads_ids() {
        let tmp = tempfile::TempDir::new().unwrap();
        let db = Database::open_in_memory().unwrap();
        let dune = add_by_hand(&db, "Dune", &["9780441172719"]);
        let csv = write_isbn_csv(
            tmp.path(),
            &[
                r#"3,Dune,Frank Herbert,,="9780441172719",5,read,"#,
                r#"6,Neuromancer,William Gibson,,="9780441569595",4,to-read,"#,
            ],
        );
        let report = import(&db, &csv, false);
        assert_eq!(
            undo_import(&db, report.import_id.as_deref().unwrap()).unwrap(),
            1
        );
        assert_eq!(live_books(&db), 1);
        assert_eq!(goodreads_id(&db, &dune).as_deref(), Some("3"));
    }
}
