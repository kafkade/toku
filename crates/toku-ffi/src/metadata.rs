//! Metadata lookup and adding a book with metadata (R-04, R-05).
//!
//! The network calls (`toku_meta_*`) take **no database handle**, so a slow or stalled request
//! never holds a library's lock: the app checks which ISBNs it already owns with
//! `toku_find_owned_isbns` before and after a lookup, and adds with `toku_add_book_full`, both
//! short calls on the handle. Every preview carries `new_book`, the exact `toku_add_book_full`
//! input, so the app saves what it showed (with any edits) without fetching again.
//!
//! Requests go to Open Library only, through one process-wide client and pacer (one request at
//! a time, about one per second).

use std::ffi::c_char;
use std::panic::AssertUnwindSafe;
use std::sync::OnceLock;
use std::time::Duration;

use serde::Serialize;
use toku_core::Isbn;
use toku_db::{Database, NewBook, NewBookSource};
use toku_meta::{Edition, EditionHit, IsbnMatch, MetaError, OpenLibrary};

use crate::net::{self, NetError};
use crate::operation::TokuOperation;
use crate::{
    TokuDb, TokuStatus, clear_last_error, cstr_opt, cstr_to_str, ffi_guard, lock, lookup,
    set_last_error, write_json,
};

/// Limit for one whole lookup (redirects, edition, work, and authors, paced).
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(30);
/// Search results returned when the caller passes 0.
const DEFAULT_SEARCH_LIMIT: u32 = 10;
const MAX_SEARCH_LIMIT: u32 = 20;

/// The production Open Library client. Endpoints are fixed; tests pass their own client to the
/// private functions below.
pub(crate) fn open_library() -> Result<&'static OpenLibrary, NetError> {
    static CLIENT: OnceLock<Result<OpenLibrary, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| OpenLibrary::new().map_err(|e| format!("failed to create client: {e}")))
        .as_ref()
        .map_err(|e| NetError::Runtime(e.clone()))
}

/// Record the message for `toku_last_error` and map a metadata error to a status.
pub(crate) fn meta_status(error: MetaError) -> TokuStatus {
    set_last_error(&error.to_string());
    match error {
        MetaError::Unavailable(_) => TokuStatus::ErrorNetwork,
        MetaError::TimedOut => TokuStatus::ErrorTimeout,
        MetaError::NotFound(_) => TokuStatus::ErrorNotFound,
        MetaError::Provider { .. } | MetaError::Parse(_) => TokuStatus::ErrorProvider,
        MetaError::InvalidInput(_) => TokuStatus::ErrorInvalidArgument,
        MetaError::Io(_) => TokuStatus::ErrorDb,
    }
}

pub(crate) fn db_status(error: toku_db::DbError, context: &str) -> TokuStatus {
    match error {
        toku_db::DbError::InvalidInput(msg) => {
            set_last_error(&msg);
            TokuStatus::ErrorInvalidArgument
        }
        toku_db::DbError::NotFound(msg) => {
            set_last_error(&msg);
            TokuStatus::ErrorNotFound
        }
        toku_db::DbError::Conflict(msg) => {
            set_last_error(&msg);
            TokuStatus::ErrorConflict
        }
        e => {
            set_last_error(&format!("{context}: {e}"));
            TokuStatus::ErrorDb
        }
    }
}

/// An edition to show before adding.
#[derive(Debug, Serialize)]
struct Preview {
    source: &'static str,
    edition_key: String,
    work_key: Option<String>,
    title: String,
    subtitle: Option<String>,
    authors: Vec<String>,
    /// The edition named no authors, so these are the work's.
    authors_from_work: bool,
    page_count: Option<i32>,
    /// Shown only; the library doesn't store publishers yet.
    publishers: Vec<String>,
    publish_date: Option<String>,
    /// Open Library language code, for example `eng`.
    language: Option<String>,
    /// The requested ISBN first (ISBN-13), then the edition's own.
    isbns: Vec<String>,
    /// `edition` when the edition lists the requested ISBN, `redirect` when only Open Library's
    /// ISBN index pointed to it; `null` for a lookup by key.
    isbn_matched_by: Option<&'static str>,
    cover_id: Option<i64>,
    cover_url: Option<String>,
    description: Option<String>,
    new_book: NewBook,
}

impl Preview {
    fn new(edition: Edition, requested: Option<&Isbn>, matched_by: Option<IsbnMatch>) -> Self {
        let mut isbns: Vec<String> = Vec::new();
        let candidates = requested
            .map(Isbn::to_isbn13)
            .into_iter()
            .chain(edition.isbn_13.iter().cloned())
            .chain(edition.isbn_10.iter().cloned());
        for isbn in candidates {
            if !isbns.contains(&isbn) {
                isbns.push(isbn);
            }
        }
        let new_book = NewBook {
            title: edition.title.clone(),
            subtitle: edition.subtitle.clone(),
            authors: edition.authors.clone(),
            authors_from_work: edition.authors_from_work,
            page_count: edition.page_count.filter(|p| *p > 0),
            pub_date: edition.publish_date.clone(),
            language: edition.language.clone(),
            description: edition.description.clone(),
            isbns: isbns.clone(),
            source: NewBookSource::OpenLibrary,
            openlibrary_edition_key: Some(edition.edition_key.clone()),
            openlibrary_work_key: edition.work_key.clone(),
            cover_id: edition.cover_id,
            ..NewBook::default()
        };
        Preview {
            source: "open_library",
            edition_key: edition.edition_key,
            work_key: edition.work_key,
            title: edition.title,
            subtitle: edition.subtitle,
            authors: edition.authors,
            authors_from_work: edition.authors_from_work,
            page_count: edition.page_count,
            publishers: edition.publishers,
            publish_date: edition.publish_date,
            language: edition.language,
            isbns,
            isbn_matched_by: matched_by.map(|m| match m {
                IsbnMatch::Edition => "edition",
                IsbnMatch::Redirect => "redirect",
            }),
            cover_url: edition.cover_id.map(|id| toku_meta::cover_url(id, 'M')),
            cover_id: edition.cover_id,
            description: edition.description,
            new_book,
        }
    }
}

/// One search result: a work's best edition for the preferred language. Pages aren't known
/// until the edition is looked up with `toku_meta_lookup_edition`.
#[derive(Debug, Serialize)]
struct SearchHit {
    /// `null` when Open Library has no edition for the work.
    edition_key: Option<String>,
    work_key: String,
    title: String,
    subtitle: Option<String>,
    authors: Vec<String>,
    language: Option<String>,
    isbns: Vec<String>,
    publishers: Vec<String>,
    publish_date: Option<String>,
    first_publish_year: Option<i32>,
    edition_count: i32,
    cover_id: Option<i64>,
    cover_url: Option<String>,
}

impl From<EditionHit> for SearchHit {
    fn from(hit: EditionHit) -> Self {
        SearchHit {
            edition_key: hit.edition_key,
            work_key: hit.work_key,
            title: hit.title,
            subtitle: hit.subtitle,
            authors: hit.authors,
            language: hit.language,
            isbns: hit.isbns,
            publishers: hit.publishers,
            publish_date: hit.publish_date,
            first_publish_year: hit.first_publish_year,
            edition_count: hit.edition_count,
            cover_url: hit.cover_id.map(|id| toku_meta::cover_url(id, 'M')),
            cover_id: hit.cover_id,
        }
    }
}

/// Run a metadata request on the network runtime, blocking until it ends, times out, or `op`
/// is cancelled.
pub(crate) fn run<T, F>(op: *const TokuOperation, make: impl FnOnce() -> F) -> Result<T, TokuStatus>
where
    F: Future<Output = Result<T, MetaError>>,
{
    let state = unsafe { TokuOperation::state(op) };
    match net::block_on(make, LOOKUP_TIMEOUT, state) {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(e)) => Err(meta_status(e)),
        Err(e) => Err(e.into_status()),
    }
}

fn lookup_isbn_with(
    ol: &OpenLibrary,
    isbn: &str,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    let Ok(isbn) = Isbn::parse_strict(isbn) else {
        set_last_error(&format!("\"{isbn}\" isn't a valid ISBN."));
        return TokuStatus::ErrorInvalidArgument;
    };
    match run(op, || ol.edition_by_isbn(&isbn)) {
        Ok(found) => write_json(
            &Preview::new(found.edition, Some(&isbn), Some(found.matched_by)),
            out_json,
        ),
        Err(status) => status,
    }
}

fn lookup_edition_with(
    ol: &OpenLibrary,
    key: &str,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    if let Err(e) = toku_meta::edition_key(key) {
        return meta_status(e);
    }
    match run(op, || ol.edition_by_key(key)) {
        Ok(edition) => write_json(&Preview::new(edition, None, None), out_json),
        Err(status) => status,
    }
}

fn search_with(
    ol: &OpenLibrary,
    query: &str,
    limit: u32,
    lang: Option<&str>,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    if query.trim().is_empty() {
        set_last_error("Type a title, author, or ISBN to search.");
        return TokuStatus::ErrorInvalidArgument;
    }
    let limit = match limit {
        0 => DEFAULT_SEARCH_LIMIT,
        n => n.min(MAX_SEARCH_LIMIT),
    } as usize;
    let lang = lang.map(str::trim).filter(|l| !l.is_empty());
    match run(op, || ol.search_editions(query, limit, lang)) {
        Ok(hits) => write_json(
            &hits.into_iter().map(SearchHit::from).collect::<Vec<_>>(),
            out_json,
        ),
        Err(status) => status,
    }
}

/// Look up an ISBN (10 or 13, hyphens allowed) in Open Library and write the edition preview as
/// JSON to `*out_json` (see the module docs; free with `toku_free_string`).
///
/// Errors: `ERROR_INVALID_ARGUMENT` (not an ISBN), `ERROR_NOT_FOUND`, `ERROR_NETWORK` (offline),
/// `ERROR_PROVIDER`, `ERROR_TIMEOUT` (30 s), `ERROR_CANCELLED`. Message from `toku_last_error`
/// on this thread.
///
/// Blocks the calling thread: call it off the main thread, and keep `op` alive until it returns.
///
/// # Safety
/// - `isbn` must be a valid NUL-terminated UTF-8 string.
/// - `op` must be null or a live operation from `toku_operation_new`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_meta_lookup_isbn(
    isbn: *const c_char,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let isbn = match unsafe { cstr_to_str(isbn) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        match open_library() {
            Ok(ol) => lookup_isbn_with(ol, isbn, op, out_json),
            Err(e) => e.into_status(),
        }
    }))
}

/// Look up an Open Library edition by key (`OL123M` or `/books/OL123M`), for example a search
/// result, and write its preview as JSON to `*out_json`. Errors as `toku_meta_lookup_isbn`.
///
/// # Safety
/// - `edition_key` must be a valid NUL-terminated UTF-8 string.
/// - `op` must be null or a live operation from `toku_operation_new`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_meta_lookup_edition(
    edition_key: *const c_char,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let key = match unsafe { cstr_to_str(edition_key) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        match open_library() {
            Ok(ol) => lookup_edition_with(ol, key, op, out_json),
            Err(e) => e.into_status(),
        }
    }))
}

/// Search Open Library by title, author, or both, and write a JSON array of results (each a
/// work's best edition for `lang`) to `*out_json`. `limit` 0 means 10; at most 20. `lang` is an
/// ISO 639-1 preference such as `en`, or null; results show each edition's actual language.
/// Errors as `toku_meta_lookup_isbn` (an empty query is `ERROR_INVALID_ARGUMENT`).
///
/// # Safety
/// - `query` must be a valid NUL-terminated UTF-8 string; `lang` null or one.
/// - `op` must be null or a live operation from `toku_operation_new`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_meta_search(
    query: *const c_char,
    limit: u32,
    lang: *const c_char,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let query = match unsafe { cstr_to_str(query) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let lang = match unsafe { cstr_opt(lang) } {
            Ok(l) => l,
            Err(st) => return st,
        };
        match open_library() {
            Ok(ol) => search_with(ol, query, limit, lang, op, out_json),
            Err(e) => e.into_status(),
        }
    }))
}

/// Which of the given ISBNs live books in the library own, in either ISBN form. `isbns_json`
/// is a JSON array of strings; writes `{"<isbn as given>": "<book id>"}` to `*out_json`.
/// Invalid ISBNs are left out. Never uses the network.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `isbns_json` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_find_owned_isbns(
    db: *mut TokuDb,
    isbns_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let json = match unsafe { cstr_to_str(isbns_json) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let isbns: Vec<String> = match serde_json::from_str(json) {
            Ok(v) => v,
            Err(e) => {
                set_last_error(&format!("expected a JSON array of ISBN strings: {e}"));
                return TokuStatus::ErrorInvalidArgument;
            }
        };
        acquire_db!(db => handle);
        match toku_db::find_owned_isbns(handle, &isbns) {
            Ok(owned) => write_json(
                &owned
                    .into_iter()
                    .map(|(isbn, id)| (isbn, id.to_string()))
                    .collect::<std::collections::BTreeMap<_, _>>(),
                out_json,
            ),
            Err(e) => db_status(e, "failed to check ISBNs"),
        }
    }))
}

#[derive(Serialize)]
struct AddResult {
    book_id: String,
    created: bool,
}

/// Add a book from a `NewBook` JSON object (a preview's `new_book`, possibly edited, or manual
/// entry), atomically with its authors, ISBNs, initial status, and provenance. Writes
/// `{"book_id": "<id>", "created": true}`, or `created: false` with the existing book's ID when
/// a live book already owns one of the ISBNs (nothing is written). Never uses the network.
///
/// Invalid input (no title, a bad ISBN, ISBNs belonging to different books, …) returns
/// `ERROR_INVALID_ARGUMENT` with a user-facing message.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `new_book_json` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_add_book_full(
    db: *mut TokuDb,
    new_book_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let json = match unsafe { cstr_to_str(new_book_json) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let new: NewBook = match serde_json::from_str(json) {
            Ok(v) => v,
            Err(e) => {
                set_last_error(&format!("invalid book: {e}"));
                return TokuStatus::ErrorInvalidArgument;
            }
        };
        acquire_db!(db => handle);
        match toku_db::add_book_full(handle, &new) {
            Ok(out) => write_json(
                &AddResult {
                    book_id: out.book_id.to_string(),
                    created: out.created,
                },
                out_json,
            ),
            Err(e) => db_status(e, "failed to add book"),
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{register, toku_close, toku_free_string, toku_get_book_detail};
    use std::collections::HashMap;
    use std::ffi::{CStr, CString};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use toku_meta::Pacer;

    const EDITION: &str = include_str!("../../toku-meta/tests/fixtures/edition_OL22597282M.json");
    const AUTHOR: &str = include_str!("../../toku-meta/tests/fixtures/author_OL79034A.json");
    const SEARCH: &str = include_str!("../../toku-meta/tests/fixtures/search_cabal_en.json");

    /// A fixture server answering by path: `(status, Location, body, delay)`.
    fn serve(routes: HashMap<&'static str, (u16, &'static str, String, u64)>) -> OpenLibrary {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let routes = routes.clone();
                std::thread::spawn(move || {
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    let _ = reader.read_line(&mut line);
                    loop {
                        let mut h = String::new();
                        if reader.read_line(&mut h).is_err() || h == "\r\n" || h.is_empty() {
                            break;
                        }
                    }
                    let path = line.split_whitespace().nth(1).unwrap_or("/");
                    let path = path.split('?').next().unwrap();
                    let (status, location, body, delay) =
                        routes
                            .get(path)
                            .cloned()
                            .unwrap_or((404, "", String::new(), 0));
                    std::thread::sleep(Duration::from_millis(delay));
                    let location = if location.is_empty() {
                        String::new()
                    } else {
                        format!("Location: {location}\r\n")
                    };
                    let _ = stream.write_all(
                        format!(
                            "HTTP/1.1 {status} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .as_bytes(),
                    );
                });
            }
        });
        OpenLibrary::with_base_url(&base, Arc::new(Pacer::new(Duration::ZERO))).unwrap()
    }

    fn dune_server() -> OpenLibrary {
        serve(HashMap::from([
            (
                "/isbn/9780441172719.json",
                (302, "/books/OL22597282M.json", String::new(), 0),
            ),
            ("/books/OL22597282M.json", (200, "", EDITION.to_string(), 0)),
            ("/authors/OL79034A.json", (200, "", AUTHOR.to_string(), 0)),
            ("/search.json", (200, "", SEARCH.to_string(), 0)),
            ("/books/OL9M.json", (200, "", "{not json".to_string(), 0)),
            ("/books/OL8M.json", (503, "", String::new(), 0)),
            ("/books/OL7M.json", (200, "", "{}".to_string(), 5_000)),
        ]))
    }

    fn take(out: *mut c_char) -> serde_json::Value {
        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap().to_string();
        unsafe { toku_free_string(out) };
        serde_json::from_str(&json).unwrap()
    }

    fn ok(status: TokuStatus, out: *mut c_char) -> serde_json::Value {
        assert!(matches!(status, TokuStatus::Ok), "{}", last_error());
        take(out)
    }

    fn last_error() -> String {
        let p = unsafe { crate::toku_last_error() };
        if p.is_null() {
            String::new()
        } else {
            unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned()
        }
    }

    fn add(db: *mut TokuDb, new_book: &serde_json::Value) -> (TokuStatus, *mut c_char) {
        let json = CString::new(new_book.to_string()).unwrap();
        let mut out = std::ptr::null_mut();
        let status = unsafe { toku_add_book_full(db, json.as_ptr(), &mut out) };
        (status, out)
    }

    fn owned(db: *mut TokuDb, isbns: &[&str]) -> serde_json::Value {
        let json = CString::new(serde_json::to_string(isbns).unwrap()).unwrap();
        let mut out = std::ptr::null_mut();
        ok(
            unsafe { toku_find_owned_isbns(db, json.as_ptr(), &mut out) },
            out,
        )
    }

    fn detail(db: *mut TokuDb, id: &str) -> serde_json::Value {
        let id = CString::new(id).unwrap();
        let mut out = std::ptr::null_mut();
        ok(
            unsafe { toku_get_book_detail(db, id.as_ptr(), &mut out) },
            out,
        )
    }

    #[test]
    fn isbn_preview_adds_the_edition_and_is_then_owned() {
        let ol = dune_server();
        let mut out = std::ptr::null_mut();
        let preview = ok(
            lookup_isbn_with(&ol, "978-0-441-17271-9", std::ptr::null(), &mut out),
            out,
        );
        assert_eq!(preview["source"], "open_library");
        assert_eq!(preview["edition_key"], "/books/OL22597282M");
        assert_eq!(preview["title"], "Dune");
        assert_eq!(preview["authors"], serde_json::json!(["Frank Herbert"]));
        assert_eq!(preview["page_count"], 535);
        assert_eq!(preview["language"], "eng");
        assert_eq!(preview["isbn_matched_by"], "edition");
        assert_eq!(
            preview["isbns"],
            serde_json::json!(["9780441172719", "0441172660", "0441172717"])
        );
        assert_eq!(preview["new_book"]["source"], "open_library");
        // The contract the Swift models decode (MetadataTests mirrors it).
        let keys = |v: &serde_json::Value| -> Vec<String> {
            let mut k: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
            k.sort();
            k
        };
        assert_eq!(
            keys(&preview),
            [
                "authors",
                "authors_from_work",
                "cover_id",
                "cover_url",
                "description",
                "edition_key",
                "isbn_matched_by",
                "isbns",
                "language",
                "new_book",
                "page_count",
                "publish_date",
                "publishers",
                "source",
                "subtitle",
                "title",
                "work_key"
            ]
        );
        assert_eq!(
            keys(&preview["new_book"]),
            [
                "authors",
                "authors_from_work",
                "cover_id",
                "description",
                "duration_minutes",
                "format",
                "isbns",
                "language",
                "openlibrary_edition_key",
                "openlibrary_work_key",
                "page_count",
                "pub_date",
                "source",
                "status",
                "subtitle",
                "title",
                "user_edited"
            ]
        );

        let db = register(Database::open_in_memory().unwrap());
        assert_eq!(owned(db, &["9780441172719"]), serde_json::json!({}));
        let (status, out) = add(db, &preview["new_book"]);
        let added = ok(status, out);
        assert_eq!(added["created"], true);
        let id = added["book_id"].as_str().unwrap().to_string();

        let book = detail(db, &id);
        assert_eq!(book["title"], "Dune");
        assert_eq!(book["authors"], serde_json::json!(["Frank Herbert"]));
        assert_eq!(book["page_count"], 535);
        assert_eq!(
            book["isbns"],
            serde_json::json!(["0441172660", "0441172717", "9780441172665", "9780441172719"])
        );
        // Owned in either form, so the app opens the book instead of looking it up again.
        assert_eq!(
            owned(db, &["0441172717", "9780441172665"])["0441172717"],
            id.as_str()
        );
        let (status, out) = add(db, &preview["new_book"]);
        assert_eq!(
            ok(status, out),
            serde_json::json!({"book_id": id, "created": false})
        );
        unsafe { toku_close(db) };
    }

    #[test]
    fn search_hit_then_edition_preview_adds_a_book_without_isbns() {
        let ol = dune_server();
        let query = "cabal barker";
        let mut out = std::ptr::null_mut();
        let hits = ok(
            search_with(&ol, query, 0, Some("en"), std::ptr::null(), &mut out),
            out,
        );
        assert_eq!(hits[0]["edition_key"], "/books/OL7255645M");
        assert_eq!(hits[0]["language"], "eng");
        assert!(hits[0]["cover_url"].as_str().unwrap().ends_with("-M.jpg"));

        // An edition record with no ISBNs is still addable.
        let mut out = std::ptr::null_mut();
        let mut edition: serde_json::Value = serde_json::from_str(EDITION).unwrap();
        edition.as_object_mut().unwrap().remove("isbn_10");
        let ol = serve(HashMap::from([
            ("/books/OL22597282M.json", (200, "", edition.to_string(), 0)),
            ("/authors/OL79034A.json", (200, "", AUTHOR.to_string(), 0)),
        ]));
        let preview = ok(
            lookup_edition_with(&ol, "OL22597282M", std::ptr::null(), &mut out),
            out,
        );
        assert_eq!(preview["isbns"], serde_json::json!([]));
        assert!(preview["isbn_matched_by"].is_null());
        let db = register(Database::open_in_memory().unwrap());
        let (status, out) = add(db, &preview["new_book"]);
        let id = ok(status, out)["book_id"].as_str().unwrap().to_string();
        assert_eq!(detail(db, &id)["isbns"], serde_json::json!([]));
        unsafe { toku_close(db) };
    }

    #[test]
    fn edited_fields_are_saved_and_marked_as_the_users() {
        let ol = dune_server();
        let mut out = std::ptr::null_mut();
        let preview = ok(
            lookup_isbn_with(&ol, "9780441172719", std::ptr::null(), &mut out),
            out,
        );
        let mut new_book = preview["new_book"].clone();
        new_book["page_count"] = 600.into();
        new_book["user_edited"] = serde_json::json!(["page_count"]);
        new_book["status"] = "reading".into();
        let db = register(Database::open_in_memory().unwrap());
        let (status, out) = add(db, &new_book);
        let id = ok(status, out)["book_id"].as_str().unwrap().to_string();
        let book = detail(db, &id);
        assert_eq!(book["page_count"], 600);
        assert_eq!(book["status"], "reading");
        let shared = lookup(db).ok().unwrap();
        let source: (String, bool) = {
            let guard = lock(&shared);
            guard
                .as_ref()
                .unwrap()
                .conn
                .query_row(
                    "SELECT source, is_user_override FROM metadata_provenance
                     WHERE book_id = ?1 AND field_name = 'page_count'",
                    [&id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap()
        };
        assert_eq!(source, ("user".to_string(), true));
        unsafe { toku_close(db) };
    }

    #[test]
    fn manual_entry_works_offline_and_bad_input_is_explained() {
        let db = register(Database::open_in_memory().unwrap());
        let (status, out) = add(
            db,
            &serde_json::json!({"title": "Notebook", "authors": ["Me"]}),
        );
        assert_eq!(ok(status, out)["created"], true);

        for bad in [
            serde_json::json!({"title": ""}),
            serde_json::json!({"title": "X", "isbns": ["123"]}),
            serde_json::json!({"title": "X", "unknown": 1}),
        ] {
            let (status, _) = add(db, &bad);
            assert!(matches!(status, TokuStatus::ErrorInvalidArgument), "{bad}");
            assert!(!last_error().is_empty());
        }
        let bad = CString::new("not json").unwrap();
        let mut out = std::ptr::null_mut();
        let status = unsafe { toku_find_owned_isbns(db, bad.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorInvalidArgument));
        unsafe { toku_close(db) };

        // A closed handle.
        let (status, _) = add(db, &serde_json::json!({"title": "Late"}));
        assert!(matches!(status, TokuStatus::ErrorClosed));
    }

    #[test]
    fn lookup_failures_map_to_statuses() {
        let ol = dune_server();
        let mut out = std::ptr::null_mut();
        let status = |s: TokuStatus| s as i32;
        let null = std::ptr::null();
        assert_eq!(
            status(lookup_isbn_with(&ol, "12345", null, &mut out)),
            TokuStatus::ErrorInvalidArgument as i32
        );
        assert_eq!(
            status(lookup_isbn_with(&ol, "9780306406157", null, &mut out)),
            TokuStatus::ErrorNotFound as i32
        );
        assert_eq!(
            status(lookup_edition_with(&ol, "OL9M", null, &mut out)),
            TokuStatus::ErrorProvider as i32
        );
        assert_eq!(
            status(lookup_edition_with(&ol, "OL8M", null, &mut out)),
            TokuStatus::ErrorProvider as i32
        );
        assert_eq!(
            status(lookup_edition_with(&ol, "/works/OL1W", null, &mut out)),
            TokuStatus::ErrorInvalidArgument as i32
        );
        assert_eq!(
            status(search_with(&ol, "  ", 5, None, null, &mut out)),
            TokuStatus::ErrorInvalidArgument as i32
        );

        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let offline =
            OpenLibrary::with_base_url(&base, Arc::new(Pacer::new(Duration::ZERO))).unwrap();
        assert_eq!(
            status(lookup_isbn_with(&offline, "9780441172719", null, &mut out)),
            TokuStatus::ErrorNetwork as i32
        );
        assert!(last_error().contains("network unavailable"));
    }

    #[test]
    fn a_stalled_lookup_is_cancelled_through_its_operation() {
        let ol = dune_server();
        let op = crate::operation::toku_operation_new();
        let op_addr = op as usize;
        let canceller = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            unsafe { crate::operation::toku_operation_cancel(op_addr as *const TokuOperation) };
        });
        let started = std::time::Instant::now();
        let mut out = std::ptr::null_mut();
        let st = lookup_edition_with(&ol, "OL7M", op, &mut out);
        canceller.join().unwrap();
        assert!(matches!(st, TokuStatus::ErrorCancelled));
        assert!(started.elapsed() < Duration::from_secs(3));
        unsafe { crate::operation::toku_operation_free(op) };
    }
}
