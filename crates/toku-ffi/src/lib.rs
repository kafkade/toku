//! C FFI bindings for Toku.
//!
//! This crate exposes a minimal C-compatible API for consuming toku-core and toku-db
//! from native frontends (Swift/iOS, C#/Windows, etc.) via cbindgen-generated headers.
//!
//! # Memory Ownership Rules
//!
//! - **Input strings** (`*const c_char`): Caller owns. Must be valid NUL-terminated UTF-8.
//!   Toku copies the data — the caller may free the input after the call returns.
//! - **Output strings** (`*mut c_char`): Toku allocates. Caller must free with
//!   [`toku_free_string`]. Passing output strings to any other deallocator is undefined
//!   behavior. `toku_free_string` accepts null safely.
//! - **Handles** (`*mut TokuDb`): Created by [`toku_open`] / [`toku_open_encrypted`],
//!   closed by [`toku_close`]. A handle is an opaque token, never a pointer to memory:
//!   using it after `toku_close` (or passing a made-up value) returns
//!   [`TokuStatus::ErrorClosed`] instead of undefined behavior.
//!
//! # Error Handling
//!
//! Every function returns a [`TokuStatus`] code. On error, call [`toku_last_error`] from
//! the **same thread**, before making another FFI call on it, to retrieve a human-readable
//! error message. The error string is thread-local and valid until the next FFI call on
//! that thread.
//!
//! # Thread Safety
//!
//! - A handle may be used from any thread. Calls on the same handle are serialized by an
//!   internal lock; calls on different handles run in parallel.
//! - [`toku_close`] waits for an in-flight call on that handle to finish, then closes the
//!   connection. Calls that start after (or are waiting during) the close return
//!   [`TokuStatus::ErrorClosed`]. This is how an app "locks" an encrypted library.
//! - Apps should still give each handle a single owner (an actor or serial queue) so that
//!   operations are ordered and `toku_last_error` is read on the calling thread.
//!
//! # Panics
//!
//! Every entry point catches panics and returns [`TokuStatus::ErrorPanic`]; the release
//! profile must keep `panic = "unwind"` for this to hold. A panic while a handle's lock is
//! held does not poison the handle: later calls proceed (SQLite rolls back any open
//! transaction when it is dropped during unwinding).
//!
//! # Network work
//!
//! Network calls (metadata lookup, covers) run on a shared runtime in [`net`] and never
//! hold a database handle. A call that fetches and then writes does the network part
//! first and only then acquires the handle, so closing a handle mid-request makes the
//! write fail with `ErrorClosed` rather than touching a closed database.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]

pub mod net;
pub mod operation;

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, CString};
use std::os::raw::c_char;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use serde::Serialize;
use toku_core::{
    Author, Book, ContributorRole, CurrentlyReadingInput, ProgressType, ReadingStatus, StatsInput,
    compute_stats,
};
use toku_db::{BookRepository, Database};

// ── Status codes ────────────────────────────────────────────────────────

/// Result codes returned by all FFI functions.
#[repr(C)]
pub enum TokuStatus {
    /// Operation succeeded.
    Ok = 0,
    /// A required pointer argument was null.
    ErrorNullPointer = 1,
    /// An input string was not valid UTF-8.
    ErrorInvalidUtf8 = 2,
    /// The requested resource was not found.
    ErrorNotFound = 3,
    /// A database or I/O error occurred.
    ErrorDb = 4,
    /// A Rust panic was caught at the FFI boundary.
    ErrorPanic = 5,
    /// A sync operation failed (network, auth, configuration, or merge error).
    ErrorSync = 6,
    /// The handle is closed, was never opened, or is not a handle at all.
    ErrorClosed = 7,
    /// The operation was cancelled through its `TokuOperation`.
    ErrorCancelled = 8,
    /// The operation did not finish within its time limit.
    ErrorTimeout = 9,
    /// The request was rejected and can be corrected (for example a status change the reading
    /// state machine doesn't allow, or a finish date before the start date). The message from
    /// `toku_last_error` is user-facing.
    ErrorInvalidArgument = 10,
    /// The network is unavailable: offline, or the metadata provider can't be reached.
    ErrorNetwork = 11,
    /// The metadata provider answered with an error (for example throttling or a server error)
    /// or with data Toku couldn't read.
    ErrorProvider = 12,
    /// A backup couldn't be decrypted: the passphrase is wrong, or the file was changed or
    /// damaged.
    ErrorWrongKey = 13,
    /// The data changed since the caller last read it (for example a sync pull while a book was
    /// being edited); nothing was written. The message is user-facing.
    ErrorConflict = 14,
    /// The binding proof for kafkade-core spec 002 only, never merged: a typed failure, which
    /// `toku_proof_last_failure` reports.
    ErrorProofFailure = 15,
}

// ── Opaque handle ───────────────────────────────────────────────────────

/// Opaque handle to an open Toku database, created by `toku_open` /
/// `toku_open_encrypted` and closed by `toku_close`.
///
/// The pointer value is a token, not an address: never dereference it. Any thread may
/// use a handle; calls on one handle are serialized. Calls on a closed or unknown handle
/// return `TOKU_STATUS_ERROR_CLOSED`.
pub struct TokuDb {
    _private: [u8; 0],
}

/// A registered connection. `None` once the handle has been closed.
type SharedDb = Arc<Mutex<Option<Database>>>;

/// Live handles by token. Tokens start at 1 and are never reused.
fn registry() -> &'static Mutex<HashMap<usize, SharedDb>> {
    static HANDLES: OnceLock<Mutex<HashMap<usize, SharedDb>>> = OnceLock::new();
    HANDLES.get_or_init(|| Mutex::new(HashMap::new()))
}

static NEXT_HANDLE: AtomicUsize = AtomicUsize::new(1);

/// Lock a mutex, recovering from poisoning. Panics are caught at the FFI boundary, and
/// SQLite rolls back an open transaction when it is dropped during unwinding, so the
/// protected state remains usable.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Register an open database and return its handle token.
fn register(db: Database) -> *mut TokuDb {
    let token = NEXT_HANDLE.fetch_add(1, Ordering::Relaxed);
    lock(registry()).insert(token, Arc::new(Mutex::new(Some(db))));
    token as *mut TokuDb
}

/// Look up a live handle. Holds the registry lock only for the lookup.
fn lookup(handle: *mut TokuDb) -> Result<SharedDb, TokuStatus> {
    if handle.is_null() {
        set_last_error("null database handle");
        return Err(TokuStatus::ErrorNullPointer);
    }
    match lock(registry()).get(&(handle as usize)) {
        Some(shared) => Ok(Arc::clone(shared)),
        None => {
            set_last_error("database handle is closed or invalid");
            Err(TokuStatus::ErrorClosed)
        }
    }
}

/// Bind `$handle: &Database` for the rest of the enclosing block, holding the handle's
/// lock until the block ends. Returns early with the right status on a null, closed, or
/// unknown handle.
macro_rules! acquire_db {
    ($db:expr => $handle:ident) => {
        let __shared = match lookup($db) {
            Ok(shared) => shared,
            Err(status) => return status,
        };
        let __guard = lock(&__shared);
        let $handle: &Database = match __guard.as_ref() {
            Some(database) => database,
            None => {
                set_last_error("database handle is closed or invalid");
                return TokuStatus::ErrorClosed;
            }
        };
    };
}

pub mod backup;
pub mod covers;
pub mod edit;
pub mod enrollment;
// The binding proof for kafkade-core spec 002. Never merged.
pub mod kafkade_proof;
pub mod metadata;
#[cfg(test)]
mod no_secret_leaks;
#[cfg(test)]
mod perf;

// ── FFI-specific DTOs ───────────────────────────────────────────────────

/// Book representation for JSON serialization across the FFI boundary.
/// Uses stable string formats rather than Rust enum variant names.
#[derive(Serialize)]
struct FfiBook {
    id: String,
    title: String,
    subtitle: Option<String>,
    status: String,
    rating: Option<i32>,
    page_count: Option<i32>,
    format: String,
    pub_date: Option<String>,
    language: Option<String>,
    authors: Vec<String>,
}

impl FfiBook {
    fn from_book(book: &Book, authors: Vec<String>) -> Self {
        Self {
            id: book.id.to_string(),
            title: book.title.clone(),
            subtitle: book.subtitle.clone(),
            status: book.status.as_str().to_string(),
            rating: book.rating,
            page_count: book.page_count,
            format: book.format.as_str().to_string(),
            pub_date: book.pub_date.clone(),
            language: book.language.clone(),
            authors,
        }
    }
}

// ── Thread-local error storage ──────────────────────────────────────────

thread_local! {
    static LAST_ERROR: RefCell<Option<CString>> = const { RefCell::new(None) };
}

fn set_last_error(msg: &str) {
    LAST_ERROR.with(|cell| {
        *cell.borrow_mut() = CString::new(msg).ok();
    });
}

fn clear_last_error() {
    LAST_ERROR.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

/// Retrieve the last error message for the current thread. Returns null if no error
/// has occurred since the last successful call. The returned pointer is valid until
/// the next FFI call on this thread — do not free it.
///
/// # Safety
/// This function accesses thread-local storage and returns a pointer that is valid
/// only until the next FFI call on the same thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_last_error() -> *const c_char {
    LAST_ERROR.with(|cell| {
        cell.borrow()
            .as_ref()
            .map(|s| s.as_ptr())
            .unwrap_or(std::ptr::null())
    })
}

// ── FFI guard macro ─────────────────────────────────────────────────────

/// Execute a closure, catching panics and converting errors to TokuStatus.
fn ffi_guard<F>(f: F) -> TokuStatus
where
    F: FnOnce() -> TokuStatus + std::panic::UnwindSafe,
{
    match std::panic::catch_unwind(f) {
        Ok(status) => status,
        Err(_) => {
            set_last_error("internal panic caught at FFI boundary");
            TokuStatus::ErrorPanic
        }
    }
}

// ── Helper: read a C string ─────────────────────────────────────────────

/// Convert a `*const c_char` to `&str`, returning an error status on null or invalid UTF-8.
///
/// # Safety
/// The caller must ensure `ptr` is a valid, NUL-terminated C string.
unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> Result<&'a str, TokuStatus> {
    if ptr.is_null() {
        set_last_error("null pointer passed where string expected");
        return Err(TokuStatus::ErrorNullPointer);
    }
    unsafe { CStr::from_ptr(ptr) }.to_str().map_err(|_| {
        set_last_error("input string is not valid UTF-8");
        TokuStatus::ErrorInvalidUtf8
    })
}

/// Allocate a C string from a Rust string. Returns null on allocation failure.
fn rust_string_to_c(s: &str) -> *mut c_char {
    match CString::new(s) {
        Ok(cs) => cs.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

// ── Public FFI functions ────────────────────────────────────────────────

/// Open (or create) a Toku database at the given file path.
/// On success, writes a handle to `*out`. The caller must eventually call `toku_close`.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
/// - `out` must be a valid pointer to a `*mut TokuDb`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_open(path: *const c_char, out: *mut *mut TokuDb) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out.is_null() {
            set_last_error("out pointer is null");
            return TokuStatus::ErrorNullPointer;
        }

        let path_str = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(status) => return status,
        };

        let db = match Database::open(Path::new(path_str)) {
            Ok(db) => db,
            Err(e) => {
                set_last_error(&format!("failed to open database: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out = register(db) };
        TokuStatus::Ok
    }))
}

/// Open an **existing** Toku database at `path` and run migrations. Unlike `toku_open`, a
/// missing file is never created: it fails with `TokuStatus::ErrorNotFound`. Use it wherever a
/// library is expected to exist, so it is never silently replaced by an empty one.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
/// - `out` must be a valid pointer to a `*mut TokuDb`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_open_existing(
    path: *const c_char,
    out: *mut *mut TokuDb,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out.is_null() {
            set_last_error("out pointer is null");
            return TokuStatus::ErrorNullPointer;
        }

        let path_str = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(status) => return status,
        };

        match Database::open_existing(Path::new(path_str)) {
            Ok(db) => {
                unsafe { *out = register(db) };
                TokuStatus::Ok
            }
            Err(e) => library_file_error("failed to open database", &e),
        }
    }))
}

/// Map a library-file error to a status, recording the message.
fn library_file_error(context: &str, e: &toku_db::DbError) -> TokuStatus {
    set_last_error(&format!("{context}: {e}"));
    match e {
        toku_db::DbError::NotFound(_) => TokuStatus::ErrorNotFound,
        _ => TokuStatus::ErrorDb,
    }
}

/// Inspect the library file at `path` read-only, without migrations, and write a JSON report
/// to `*out_json`: `is_toku_library`, `schema_version`, `current_schema_version`,
/// `integrity_problems`, `foreign_key_violations`, `counts` (table → rows). A missing file
/// fails with `TokuStatus::ErrorNotFound` and is not created. Free the JSON with
/// `toku_free_string`.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_inspect_library(
    path: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let path_str = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(status) => return status,
        };

        match toku_db::inspect_library(Path::new(path_str)) {
            Ok(report) => match serde_json::to_string(&report) {
                Ok(json) => {
                    unsafe { *out_json = rust_string_to_c(&json) };
                    TokuStatus::Ok
                }
                Err(e) => {
                    set_last_error(&format!("failed to serialize inspection: {e}"));
                    TokuStatus::ErrorDb
                }
            },
            Err(e) => library_file_error("failed to inspect library", &e),
        }
    }))
}

/// Write a consistent, self-contained copy of the library at `src` to `dst` (`VACUUM INTO`),
/// replaying a `-wal` next to `src` first. `src` must be a private copy the caller owns; `dst`
/// must not exist.
///
/// # Safety
/// - `src` and `dst` must be valid NUL-terminated UTF-8 strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_compact_copy(src: *const c_char, dst: *const c_char) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let src = match unsafe { cstr_to_str(src) } {
            Ok(s) => s,
            Err(status) => return status,
        };
        let dst = match unsafe { cstr_to_str(dst) } {
            Ok(s) => s,
            Err(status) => return status,
        };
        match toku_db::compact_copy(Path::new(src), Path::new(dst)) {
            Ok(()) => TokuStatus::Ok,
            Err(e) => library_file_error("failed to copy library", &e),
        }
    }))
}

/// Fold the WAL of a **closed** library into its main file and switch it to a single file, so
/// it can be moved with one rename. Never creates a file.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_normalize_library(path: *const c_char) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let path = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(status) => return status,
        };
        match toku_db::normalize_to_single_file(Path::new(path)) {
            Ok(()) => TokuStatus::Ok,
            Err(e) => library_file_error("failed to prepare library", &e),
        }
    }))
}

/// Open (or create) an **encrypted** Toku database at `path`, unlocking it with
/// a raw 256-bit key.
///
/// `key` must point to exactly 32 bytes (the Argon2id-derived key; the caller
/// derives it from the user's passphrase). On success, writes a handle to
/// `*out`. The caller must eventually call `toku_close`. A wrong key fails
/// cleanly with `TokuStatus::ErrorDb` (see `toku_last_error`), never a crash.
///
/// This function is only functional in builds compiled with the `sqlcipher`
/// feature; otherwise it returns `TokuStatus::ErrorDb` with an explanatory
/// message. `toku_open` is unaffected and continues to open plaintext databases.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
/// - `key` must point to `key_len` readable bytes.
/// - `out` must be a valid pointer to a `*mut TokuDb`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_open_encrypted(
    path: *const c_char,
    key: *const u8,
    key_len: usize,
    out: *mut *mut TokuDb,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out.is_null() {
            set_last_error("out pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        if key.is_null() {
            set_last_error("key pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        if key_len != 32 {
            set_last_error("key must be exactly 32 bytes");
            return TokuStatus::ErrorDb;
        }

        let path_str = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(status) => return status,
        };

        let key_bytes = unsafe { std::slice::from_raw_parts(key, key_len) };

        #[cfg(feature = "sqlcipher")]
        {
            let sync_key = match toku_core::SyncKey::from_exported_bytes(key_bytes) {
                Ok(k) => k,
                Err(e) => {
                    set_last_error(&format!("invalid key: {e}"));
                    return TokuStatus::ErrorDb;
                }
            };
            let db = match Database::open_encrypted(Path::new(path_str), &sync_key) {
                Ok(db) => db,
                Err(e) => {
                    set_last_error(&format!("failed to open encrypted database: {e}"));
                    return TokuStatus::ErrorDb;
                }
            };
            unsafe { *out = register(db) };
            TokuStatus::Ok
        }

        #[cfg(not(feature = "sqlcipher"))]
        {
            let _ = (path_str, key_bytes);
            set_last_error("this build does not include sqlcipher support");
            TokuStatus::ErrorDb
        }
    }))
}

/// Close a Toku database handle and release its connection.
///
/// Waits for an in-flight call on the same handle to finish, then closes the
/// connection; calls made afterwards (or waiting during the close) return
/// `TOKU_STATUS_ERROR_CLOSED`. Closing null, an already-closed, or an unknown handle
/// is a safe no-op.
///
/// # Safety
/// Safe to call with any value; `db` is treated as an opaque token.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_close(db: *mut TokuDb) {
    // Dropping a connection can't unwind into C: catch any panic and ignore it.
    let _ = std::panic::catch_unwind(|| {
        if db.is_null() {
            return;
        }
        enrollment::forget_held_key(db);
        let removed = lock(registry()).remove(&(db as usize));
        if let Some(shared) = removed {
            // Blocks until any in-flight call on this handle releases the lock.
            let database = lock(&shared).take();
            drop(database);
        }
    });
}

/// Add a book with a title and optional author. On success, writes the new book's
/// UUID string to `*out_id`. The caller must free `*out_id` with `toku_free_string`.
///
/// Pass null for `author` to add a book without an author.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `title` must be a valid NUL-terminated UTF-8 string.
/// - `author` may be null, or a valid NUL-terminated UTF-8 string.
/// - `out_id` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_add_book(
    db: *mut TokuDb,
    title: *const c_char,
    author: *const c_char,
    out_id: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_id.is_null() {
            set_last_error("null db or out_id pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let title_str = match unsafe { cstr_to_str(title) } {
            Ok(s) => s,
            Err(status) => return status,
        };

        let author_str = if author.is_null() {
            None
        } else {
            match unsafe { cstr_to_str(author) } {
                Ok("") => None,
                Ok(s) => Some(s),
                Err(status) => return status,
            }
        };

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);
        let book = Book::new(title_str);

        if let Err(e) = repo.create_book(&book) {
            set_last_error(&format!("failed to create book: {e}"));
            return TokuStatus::ErrorDb;
        }

        if let Some(name) = author_str {
            let a = Author::new(name);
            if let Err(e) = repo.add_book_author(&a, &book.id, ContributorRole::Author, 0) {
                set_last_error(&format!("failed to add author: {e}"));
                return TokuStatus::ErrorDb;
            }
        }

        let id_str = rust_string_to_c(&book.id.to_string());
        unsafe { *out_id = id_str };
        TokuStatus::Ok
    }))
}

/// List all books as a JSON array string. On success, writes the JSON string to
/// `*out_json`. The caller must free `*out_json` with `toku_free_string`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_list_books(
    db: *mut TokuDb,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);

        let books = match repo.list_books() {
            Ok(b) => b,
            Err(e) => {
                set_last_error(&format!("failed to list books: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        let ffi_books: Vec<FfiBook> = books
            .iter()
            .map(|b| {
                let authors = repo
                    .get_book_authors(&b.id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(a, _)| a.name)
                    .collect();
                FfiBook::from_book(b, authors)
            })
            .collect();

        let json = match serde_json::to_string(&ffi_books) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize books: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

/// Get a single book by UUID as a JSON string. On success, writes the JSON string to
/// `*out_json`. Returns `ErrorNotFound` if no book matches the ID.
/// The caller must free `*out_json` with `toku_free_string`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_get_book(
    db: *mut TokuDb,
    id: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let id_str = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(status) => return status,
        };

        let uuid = match uuid::Uuid::parse_str(id_str) {
            Ok(u) => u,
            Err(_) => {
                set_last_error("invalid UUID format");
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);

        let book = match repo.get_book(&uuid) {
            Ok(b) => b,
            Err(_) => {
                set_last_error("book not found");
                return TokuStatus::ErrorNotFound;
            }
        };

        let authors = repo
            .get_book_authors(&book.id)
            .unwrap_or_default()
            .into_iter()
            .map(|(a, _)| a.name)
            .collect();

        let ffi_book = FfiBook::from_book(&book, authors);

        let json = match serde_json::to_string(&ffi_book) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize book: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

// ── FFI-specific DTOs (tags, shelves, import) ───────────────────────────

#[derive(Serialize)]
struct FfiTag {
    name: String,
    tag_type: String,
    count: i64,
}

#[derive(Serialize)]
struct FfiImportReport {
    dry_run: bool,
    total_rows: usize,
    imported: usize,
    skipped: usize,
    /// Skipped rows recognized by ISBN whose Goodreads id gets recorded (part of `skipped`).
    linked: usize,
    updated: usize,
    errors: usize,
    /// Per-row problems (capped); `errors` is the full count.
    error_details: Vec<String>,
    /// Data in the file that won't be imported, summarized per field.
    warnings: Vec<String>,
    imported_samples: Vec<toku_import::RowSummary>,
    skipped_samples: Vec<toku_import::RowSummary>,
    updated_samples: Vec<toku_import::RowSummary>,
    /// Newly imported books by reading status.
    status_counts: std::collections::HashMap<String, usize>,
    import_id: Option<String>,
}

impl FfiImportReport {
    fn new(report: toku_import::ImportReport, dry_run: bool) -> Self {
        Self {
            dry_run,
            total_rows: report.total_rows,
            imported: report.imported,
            skipped: report.skipped,
            linked: report.linked,
            updated: report.updated,
            errors: report.errors,
            error_details: report.error_details,
            warnings: report.warnings,
            imported_samples: report.imported_samples,
            skipped_samples: report.skipped_samples,
            updated_samples: report.updated_samples,
            status_counts: report.status_counts,
            import_id: report.import_id,
        }
    }
}

/// Feeds import progress into a [`operation::TokuOperation`] and relays cancellation.
struct OperationObserver<'a> {
    state: &'a operation::OperationState,
}

impl toku_import::ImportObserver for OperationObserver<'_> {
    fn on_event(
        &mut self,
        event: &toku_import::ImportEvent,
    ) -> Result<(), toku_import::ImportError> {
        self.state.set_progress(event.row, event.total);
        Ok(())
    }

    fn is_cancelled(&self) -> bool {
        self.state.is_cancelled()
    }
}

// ── Additional public FFI functions ─────────────────────────────────────

/// Delete a book by UUID. Returns `ErrorNotFound` if no book matches.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_delete_book(db: *mut TokuDb, id: *const c_char) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let id_str = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(status) => return status,
        };

        let uuid = match uuid::Uuid::parse_str(id_str) {
            Ok(u) => u,
            Err(_) => {
                set_last_error("invalid UUID format");
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);

        match repo.delete_book(&uuid) {
            Ok(true) => TokuStatus::Ok,
            Ok(false) => {
                set_last_error("book not found");
                TokuStatus::ErrorNotFound
            }
            Err(e) => {
                set_last_error(&format!("failed to delete book: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Update a book's reading status. `status` must be one of:
/// `want-to-read`, `reading`, `read`, `on-hold`, `did-not-finish`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
/// - `status` must be a valid NUL-terminated status string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_update_book_status(
    db: *mut TokuDb,
    id: *const c_char,
    status: *const c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let id_str = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let status_str = match unsafe { cstr_to_str(status) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        let uuid = match uuid::Uuid::parse_str(id_str) {
            Ok(u) => u,
            Err(_) => {
                set_last_error("invalid UUID format");
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        let reading_status = match ReadingStatus::from_str(status_str) {
            Ok(s) => s,
            Err(_) => {
                set_last_error(&format!("invalid status: {status_str}"));
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        acquire_db!(db => handle);
        // Follows the reading state machine (R-08): Reading starts or resumes a reading,
        // Read finishes it (without rating or note); see `toku_finish_reading`.
        tracker_status(
            toku_db::ReadingTracker::new(handle).set_status(&uuid, reading_status),
            "failed to update status",
        )
    }))
}

/// Map a reading-tracker result to a status, recording the message.
fn tracker_status(result: Result<(), toku_db::DbError>, context: &str) -> TokuStatus {
    match result {
        Ok(()) => TokuStatus::Ok,
        Err(toku_db::DbError::InvalidInput(msg)) => {
            set_last_error(&msg);
            TokuStatus::ErrorInvalidArgument
        }
        Err(toku_db::DbError::NotFound(msg)) => {
            set_last_error(&format!("not found: {msg}"));
            TokuStatus::ErrorNotFound
        }
        Err(e) => {
            set_last_error(&format!("{context}: {e}"));
            TokuStatus::ErrorDb
        }
    }
}

/// Parse an optional RFC 3339 date argument (null = now).
///
/// # Safety
/// `ptr` must be null or a valid NUL-terminated UTF-8 string.
unsafe fn date_arg(
    ptr: *const c_char,
) -> Result<Option<chrono::DateTime<chrono::Utc>>, TokuStatus> {
    match unsafe { cstr_opt(ptr) }? {
        None => Ok(None),
        Some(s) => toku_db::reading::parse_date(s).map(Some).map_err(|e| {
            set_last_error(&e.to_string());
            TokuStatus::ErrorInvalidArgument
        }),
    }
}

/// Start reading a book (R-08): from Want to Read or Read (a reread) a new reading begins;
/// from On Hold or Abandoned the open reading resumes. `started_at` is an RFC 3339 date, or
/// null for now; dates are UTC days and can't be after today. A status change the reading state
/// machine doesn't allow returns `ErrorInvalidArgument` with a user-facing message.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string; `started_at` null or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_start_reading(
    db: *mut TokuDb,
    id: *const c_char,
    started_at: *const c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let uuid = match unsafe { uuid_arg(id) } {
            Ok(u) => u,
            Err(st) => return st,
        };
        let at = match unsafe { date_arg(started_at) } {
            Ok(d) => d,
            Err(st) => return st,
        };
        acquire_db!(db => handle);
        tracker_status(
            toku_db::ReadingTracker::new(handle).start(&uuid, at),
            "failed to start reading",
        )
    }))
}

/// Finish reading a book (R-08): Reading → Read, closing the reading with its finish date
/// (RFC 3339, null for now), a rating 0–10 in half stars (-1 for none; mirrored to the book),
/// and an optional note (null or empty for none).
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string; `finished_at` and `notes` null or valid
///   strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_finish_reading(
    db: *mut TokuDb,
    id: *const c_char,
    finished_at: *const c_char,
    rating: i32,
    notes: *const c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let uuid = match unsafe { uuid_arg(id) } {
            Ok(u) => u,
            Err(st) => return st,
        };
        let at = match unsafe { date_arg(finished_at) } {
            Ok(d) => d,
            Err(st) => return st,
        };
        let notes = match unsafe { cstr_opt(notes) } {
            Ok(n) => n.map(str::to_string),
            Err(st) => return st,
        };
        acquire_db!(db => handle);
        tracker_status(
            toku_db::ReadingTracker::new(handle).finish(
                &uuid,
                toku_db::FinishInput {
                    at,
                    rating: (rating >= 0).then_some(rating),
                    notes,
                },
            ),
            "failed to finish reading",
        )
    }))
}

/// Abandon a book (Reading or On Hold → Abandoned) with an optional note saying why (null or
/// empty for none). The reading stays open so it can resume; the note is stored on it and
/// synced. A status change the reading state machine doesn't allow returns
/// `ErrorInvalidArgument` with a user-facing message.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string; `note` null or a valid string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_abandon_reading(
    db: *mut TokuDb,
    id: *const c_char,
    note: *const c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let uuid = match unsafe { uuid_arg(id) } {
            Ok(u) => u,
            Err(st) => return st,
        };
        let note = match unsafe { cstr_opt(note) } {
            Ok(n) => n,
            Err(st) => return st,
        };
        acquire_db!(db => handle);
        tracker_status(
            toku_db::ReadingTracker::new(handle).abandon(&uuid, note),
            "failed to abandon the book",
        )
    }))
}

/// Delete a mistaken progress entry by its id. Emits a Progress Delete sync op.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_delete_progress(db: *mut TokuDb, id: *const c_char) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let uuid = match unsafe { uuid_arg(id) } {
            Ok(u) => u,
            Err(st) => return st,
        };
        acquire_db!(db => handle);
        tracker_status(
            toku_db::ReadingTracker::new(handle).delete_progress(&uuid),
            "failed to delete progress",
        )
    }))
}

/// Parse a UUID argument.
///
/// # Safety
/// `ptr` must be a valid NUL-terminated UTF-8 string.
unsafe fn uuid_arg(ptr: *const c_char) -> Result<uuid::Uuid, TokuStatus> {
    let s = unsafe { cstr_to_str(ptr) }?;
    uuid::Uuid::parse_str(s).map_err(|_| {
        set_last_error("invalid UUID format");
        TokuStatus::ErrorInvalidUtf8
    })
}

/// Update a book's rating (0–10 scale). Pass -1 to clear the rating.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_update_book_rating(
    db: *mut TokuDb,
    id: *const c_char,
    rating: i32,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let id_str = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        let uuid = match uuid::Uuid::parse_str(id_str) {
            Ok(u) => u,
            Err(_) => {
                set_last_error("invalid UUID format");
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        if !(-1..=10).contains(&rating) {
            set_last_error("rating must be -1 (clear) or 0–10");
            return TokuStatus::ErrorInvalidUtf8;
        }

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);

        // -1 means clear — update to 0 and let the app interpret
        let actual_rating = if rating == -1 { 0 } else { rating };

        match repo.update_book_rating(&uuid, actual_rating) {
            Ok(true) => {
                // `update_book_rating` emits the Book Update sync op atomically
                // with the write, identical to the CLI path.
                TokuStatus::Ok
            }
            Ok(false) => {
                set_last_error("book not found");
                TokuStatus::ErrorNotFound
            }
            Err(e) => {
                set_last_error(&format!("failed to update rating: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Log a reading-progress entry for a book.
///
/// `progress_type` is one of `"page"`, `"percent"`, `"chapter"`, or `"duration"`
/// (minutes, for audiobooks). `value` is the corresponding page number, percentage
/// (0–100), chapter number, or minute count.
///
/// Progress entries are immutable and append-only. When sync is configured, a
/// `progress` op is recorded so the entry flows through the op-log to other devices.
/// If an active reading session exists for the book, the entry is linked to it.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
/// - `progress_type` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_log_progress(
    db: *mut TokuDb,
    id: *const c_char,
    progress_type: *const c_char,
    value: i32,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() {
            set_last_error("null db pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let id_str = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let type_str = match unsafe { cstr_to_str(progress_type) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        let uuid = match uuid::Uuid::parse_str(id_str) {
            Ok(u) => u,
            Err(_) => {
                set_last_error("invalid UUID format");
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        let ptype = match ProgressType::from_str(type_str) {
            Ok(t) => t,
            Err(_) => {
                set_last_error(&format!(
                    "invalid progress type: {type_str} (expected page, percent, chapter, or duration)"
                ));
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        acquire_db!(db => handle);
        // The book must be Reading; the entry joins its current reading. Emits the Progress
        // Create sync op atomically with the write, identical to the CLI path.
        tracker_status(
            toku_db::ReadingTracker::new(handle)
                .log_progress(&uuid, ptype, value, None)
                .map(|_| ()),
            "failed to log progress",
        )
    }))
}

/// Search books using full-text search. Results are returned as a JSON array.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `query` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_search_books(
    db: *mut TokuDb,
    query: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let query_str = match unsafe { cstr_to_str(query) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);

        let books = match repo.search_books(query_str) {
            Ok(b) => b,
            Err(e) => {
                set_last_error(&format!("search failed: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        let ffi_books: Vec<FfiBook> = books
            .iter()
            .map(|b| {
                let authors = repo
                    .get_book_authors(&b.id)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|(a, _)| a.name)
                    .collect();
                FfiBook::from_book(b, authors)
            })
            .collect();

        let json = match serde_json::to_string(&ffi_books) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize results: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

/// Query one page of the library: search text, filters, sort, and paging, as JSON.
///
/// `query_json` is a `BookQuery` object (every field optional): `text`, `status`, `tag`,
/// `tag_type`, `shelf`, `sort` (`title`, `author`, `rating`, `status`, `pages`, `date_added`),
/// `descending`, `limit` (default 100, max 500), `offset`. The result is a `BookPage`:
/// `total`, `offset`, `books`, `text_applied`. Free it with `toku_free_string`.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `query_json` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_query_books(
    db: *mut TokuDb,
    query_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let query_str = match unsafe { cstr_to_str(query_json) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let query: toku_db::BookQuery = match serde_json::from_str(query_str) {
            Ok(q) => q,
            Err(e) => {
                set_last_error(&format!("invalid query: {e}"));
                return TokuStatus::ErrorDb;
            }
        };
        acquire_db!(db => handle);
        match toku_db::query_books(handle, &query) {
            Ok(page) => write_json(&page, out_json),
            Err(e) => {
                set_last_error(&format!("query failed: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// The Reading screen as JSON: `reading` (books being read, most recent activity first, each
/// with `duration_minutes`, `current_progress`, and `started_at`), `want_to_read` (the `want`
/// newest Want to Read books), `want_to_read_total`, and `finished_in_year` (readings finished
/// in the UTC `year`, as the statistics count them).
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_now_reading(
    db: *mut TokuDb,
    year: i32,
    want: u32,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        acquire_db!(db => handle);
        match toku_db::now_reading(handle, year, want.min(50)) {
            Ok(now) => write_json(&now, out_json),
            Err(e) => {
                set_last_error(&format!("failed to load the books being read: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Everything the book screen shows, as JSON: the book's list fields plus `description`,
/// `duration_minutes`, `contributors` (name, role), `isbns`, `goodreads_id`, `calibre_id`,
/// `publisher`, `read_count`, `review` (text), `notes` (id, content, created_at; newest
/// first), `tags` (name, tag_type), `shelves`, `sessions` (newest first), and
/// `recent_progress` (newest first, at most 200). `ErrorNotFound` for an unknown or deleted
/// book.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_get_book_detail(
    db: *mut TokuDb,
    id: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let id_str = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let Ok(uuid) = uuid::Uuid::parse_str(id_str) else {
            set_last_error("invalid UUID format");
            return TokuStatus::ErrorInvalidUtf8;
        };
        acquire_db!(db => handle);
        match toku_db::book_detail(handle, &uuid) {
            Ok(detail) => write_json(&detail, out_json),
            Err(toku_db::DbError::NotFound(_)) => {
                set_last_error("book not found");
                TokuStatus::ErrorNotFound
            }
            Err(e) => {
                set_last_error(&format!("failed to load book: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Create a NEW demo library file at `path` (the shared test fixture: 129 books, tags,
/// shelves, finishes this year and last year). Fails if `path` exists; never touches an
/// existing library, and leaves nothing behind on failure. For tests and UI tests.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_create_demo_library(path: *const c_char) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let path = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        match toku_db::fixtures::create_demo_library(
            Path::new(path),
            chrono::Utc::now().date_naive(),
        ) {
            Ok(()) => TokuStatus::Ok,
            Err(e) => {
                set_last_error(&format!("failed to create demo library: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Create a NEW library at `path` with `count` generated books, each with an ISBN (for
/// checking a large grid). Same safety as `toku_create_demo_library`. For tests and UI tests.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_create_large_library(path: *const c_char, count: u32) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let path = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        match toku_db::fixtures::create_large_library(
            Path::new(path),
            chrono::Utc::now().date_naive(),
            count.min(10_000) as usize,
        ) {
            Ok(()) => TokuStatus::Ok,
            Err(e) => {
                set_last_error(&format!("failed to create the library: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Create a NEW library at `path` shaped like a long-time reader's: `books` books (at most
/// 20,000) and exactly `progress` progress entries (at most 200,000), with authors, tags,
/// shelves, and fifteen years of readings — the N-06 performance fixture is 5,000 / 50,000.
/// Same safety as `toku_create_demo_library`. For tests and UI tests.
///
/// # Safety
/// - `path` must be a valid NUL-terminated UTF-8 string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_create_perf_library(
    path: *const c_char,
    books: u32,
    progress: u32,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let path = match unsafe { cstr_to_str(path) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        if books > 20_000 || progress > 200_000 {
            set_last_error("the performance library is at most 20,000 books and 200,000 entries");
            return TokuStatus::ErrorInvalidArgument;
        }
        match toku_db::fixtures::create_perf_library(
            Path::new(path),
            chrono::Utc::now().date_naive(),
            books as usize,
            progress as usize,
        ) {
            Ok(()) => TokuStatus::Ok,
            Err(e) => {
                set_last_error(&format!("failed to create the library: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Serialize `value` into `*out_json`.
fn write_json<T: Serialize>(value: &T, out_json: *mut *mut c_char) -> TokuStatus {
    match serde_json::to_string(value) {
        Ok(json) => {
            unsafe { *out_json = rust_string_to_c(&json) };
            TokuStatus::Ok
        }
        Err(e) => {
            set_last_error(&format!("failed to serialize result: {e}"));
            TokuStatus::ErrorDb
        }
    }
}

/// Get reading statistics as a JSON object. Pass `year = 0` for all-time stats,
/// or a specific year (e.g. 2025) for year-scoped stats.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_get_stats(
    db: *mut TokuDb,
    year: i32,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);
        let year_opt = if year == 0 { None } else { Some(year) };

        let stats = match gather_stats_for_ffi(&repo, year_opt) {
            Ok(s) => s,
            Err(e) => {
                set_last_error(&format!("failed to compute stats: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        let json = match serde_json::to_string(&stats) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize stats: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

/// List all tags with their counts as a JSON array.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_list_tags(db: *mut TokuDb, out_json: *mut *mut c_char) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);

        let tags = match repo.list_tags_with_counts() {
            Ok(t) => t,
            Err(e) => {
                set_last_error(&format!("failed to list tags: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        let ffi_tags: Vec<FfiTag> = tags
            .into_iter()
            .map(|(tag, count)| FfiTag {
                name: tag.name,
                tag_type: tag.tag_type.as_str().to_string(),
                count,
            })
            .collect();

        let json = match serde_json::to_string(&ffi_tags) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize tags: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

/// Get tags for a specific book as a JSON array.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `id` must be a valid NUL-terminated UUID string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_get_book_tags(
    db: *mut TokuDb,
    id: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let id_str = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        let uuid = match uuid::Uuid::parse_str(id_str) {
            Ok(u) => u,
            Err(_) => {
                set_last_error("invalid UUID format");
                return TokuStatus::ErrorInvalidUtf8;
            }
        };

        acquire_db!(db => handle);
        let repo = BookRepository::new(handle);

        let tags = match repo.get_book_tags(&uuid) {
            Ok(t) => t,
            Err(e) => {
                set_last_error(&format!("failed to get book tags: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        let ffi_tags: Vec<FfiTag> = tags
            .into_iter()
            .map(|tag| FfiTag {
                name: tag.name,
                tag_type: tag.tag_type.as_str().to_string(),
                count: 0,
            })
            .collect();

        let json = match serde_json::to_string(&ffi_tags) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize tags: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

/// List all shelves as a JSON array.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_list_shelves(
    db: *mut TokuDb,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        acquire_db!(db => handle);

        let ffi_shelves = match toku_db::list_shelves_with_counts(handle) {
            Ok(s) => s,
            Err(e) => {
                set_last_error(&format!("failed to list shelves: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        let json = match serde_json::to_string(&ffi_shelves) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize shelves: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

/// Import books from a Goodreads CSV export. Returns an import report as JSON.
/// Set `dry_run` to true to preview: the import runs in full and is then rolled back,
/// so the report matches what a real import of the same file would do.
///
/// Same as `toku_import_goodreads_op` without progress or cancellation.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `csv_path` must be a valid NUL-terminated file path.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_import_goodreads(
    db: *mut TokuDb,
    csv_path: *const c_char,
    dry_run: bool,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    unsafe { toku_import_goodreads_op(db, csv_path, dry_run, std::ptr::null(), out_json) }
}

/// Import (or, with `dry_run`, preview) a Goodreads CSV export with progress and
/// cancellation through `op` (may be null). Returns an import report as JSON.
///
/// - Progress: poll `toku_operation_progress(op, ..)` from any thread; it reports rows
///   processed of total rows.
/// - Cancellation: `toku_operation_cancel(op)` stops the import before the next row or
///   before commit and returns `TOKU_STATUS_ERROR_CANCELLED`; nothing is written. A
///   cancel that arrives after the commit has no effect and the call returns OK.
/// - Books whose Goodreads `Book Id` is already in the library are skipped untouched, and so
///   are rows whose ISBN belongs to a book already there; such a book without a Goodreads id
///   gets the row's (`linked`, part of `skipped`), so later imports find it by id. Rows without
///   a `Book Id` are reported in `error_details` and skipped.
/// - The handle stays locked for the whole call; keep `op` alive until it returns.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `csv_path` must be a valid NUL-terminated file path.
/// - `op` must be null or a live operation from `toku_operation_new`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_import_goodreads_op(
    db: *mut TokuDb,
    csv_path: *const c_char,
    dry_run: bool,
    op: *const operation::TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if db.is_null() || out_json.is_null() {
            set_last_error("null db or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }

        let path_str = match unsafe { cstr_to_str(csv_path) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let state = unsafe { operation::TokuOperation::state(op) };

        acquire_db!(db => handle);
        let opts = toku_import::GoodreadsImportOptions { dry_run };
        let mut observer = state.map(|state| OperationObserver { state });
        let observer_ref = observer
            .as_mut()
            .map(|o| o as &mut dyn toku_import::ImportObserver);

        let report =
            match toku_import::import_goodreads(handle, Path::new(path_str), &opts, observer_ref) {
                Ok(r) => r,
                Err(toku_import::ImportError::Cancelled) => {
                    set_last_error("import cancelled");
                    return TokuStatus::ErrorCancelled;
                }
                Err(e) => {
                    set_last_error(&format!("import failed: {e}"));
                    return TokuStatus::ErrorDb;
                }
            };

        let json = match serde_json::to_string(&FfiImportReport::new(report, dry_run)) {
            Ok(j) => j,
            Err(e) => {
                set_last_error(&format!("failed to serialize report: {e}"));
                return TokuStatus::ErrorDb;
            }
        };

        unsafe { *out_json = rust_string_to_c(&json) };
        TokuStatus::Ok
    }))
}

// ── Sync ────────────────────────────────────────────────────────────────

/// Read an optional C string: null → `None`, otherwise borrow as `&str`.
///
/// # Safety
/// `ptr` must be null or a valid NUL-terminated UTF-8 string.
unsafe fn cstr_opt<'a>(ptr: *const c_char) -> Result<Option<&'a str>, TokuStatus> {
    if ptr.is_null() {
        Ok(None)
    } else {
        unsafe { cstr_to_str(ptr) }.map(Some)
    }
}

/// Serialize a sync outcome to JSON and write it to `*out_json`.
fn write_sync_json<T: Serialize>(value: &T, out_json: *mut *mut c_char) -> TokuStatus {
    match serde_json::to_string(value) {
        Ok(json) => {
            unsafe { *out_json = rust_string_to_c(&json) };
            TokuStatus::Ok
        }
        Err(e) => {
            set_last_error(&format!("failed to serialize sync result: {e}"));
            TokuStatus::ErrorSync
        }
    }
}

/// Initialize sync: register this device with the server, persist the auth token and
/// sync configuration under `data_dir`, and (optionally) enable client-side encryption.
///
/// - `data_dir`: directory holding `toku.db` and `config.toml` (the app's data dir).
/// - `server`: sync server base URL (e.g. `https://sync.example.com`).
/// - `device_name`: human-readable device name, or null to derive one from the host name.
/// - `passphrase`: encryption passphrase, or null to disable encryption.
///
/// On success, writes a JSON object describing the initialized sync state to `*out_json`.
/// The caller must free `*out_json` with `toku_free_string`.
///
/// # Safety
/// - `data_dir` and `server` must be valid NUL-terminated UTF-8 strings.
/// - `device_name` and `passphrase` must each be null or a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_init(
    data_dir: *const c_char,
    server: *const c_char,
    device_name: *const c_char,
    passphrase: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }

        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let server = match unsafe { cstr_to_str(server) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let device_name = match unsafe { cstr_opt(device_name) } {
            Ok(v) => v.map(str::to_string),
            Err(st) => return st,
        };
        let passphrase = match unsafe { cstr_opt(passphrase) } {
            Ok(v) => v,
            Err(st) => return st,
        };

        match toku_sync_client::init(Path::new(data_dir), server, None, device_name, passphrase) {
            Ok(outcome) => write_sync_json(&outcome, out_json),
            Err(e) => {
                set_last_error(&format!("sync init failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

/// Push all locally pending ops to the configured sync server.
///
/// On success, writes a JSON object (`pushed`, `accepted`, `duplicates`, `cursor`,
/// `up_to_date`) to `*out_json`, which the caller must free with `toku_free_string`.
///
/// # Safety
/// - `data_dir` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_push(
    data_dir: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        match toku_sync_client::push(Path::new(data_dir)) {
            Ok(outcome) => write_sync_json(&outcome, out_json),
            Err(e) => {
                set_last_error(&format!("sync push failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

/// Pull remote ops from the configured sync server and apply them locally.
///
/// On success, writes a JSON object (`pulled`, `cursor`) to `*out_json`, which the
/// caller must free with `toku_free_string`.
///
/// # Safety
/// - `data_dir` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_pull(
    data_dir: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        match toku_sync_client::pull(Path::new(data_dir)) {
            Ok(outcome) => write_sync_json(&outcome, out_json),
            Err(e) => {
                set_last_error(&format!("sync pull failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

/// Report the current sync status: configuration, pending op count, cursors, and the
/// number of registered devices.
///
/// On success, writes a JSON object to `*out_json`, which the caller must free with
/// `toku_free_string`. Fails with `ErrorSync` if sync is not configured.
///
/// # Safety
/// - `data_dir` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_status(
    data_dir: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        match toku_sync_client::status(Path::new(data_dir)) {
            Ok(outcome) => write_sync_json(&outcome, out_json),
            Err(e) => {
                set_last_error(&format!("sync status failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

/// List the devices registered to this library on the sync server, as a JSON array.
///
/// On success, writes the array to `*out_json`, which the caller must free with
/// `toku_free_string`.
///
/// # Safety
/// - `data_dir` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_devices(
    data_dir: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        match toku_sync_client::devices(Path::new(data_dir)) {
            Ok(devices) => write_sync_json(&devices, out_json),
            Err(e) => {
                set_last_error(&format!("sync devices failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

/// Serializable mirror of [`toku_db::SyncConflict`] for FFI JSON output.
///
/// `toku_db::SyncConflict` does not derive `Serialize`, so conflicts are mapped
/// into this struct (snake_case fields, decoded as camelCase on the Swift side).
#[derive(Serialize)]
struct FfiSyncConflict {
    id: String,
    entity_type: String,
    entity_id: String,
    field_name: Option<String>,
    local_value: Option<String>,
    remote_value: Option<String>,
    local_hlc: String,
    remote_hlc: String,
    created_at: String,
}

impl From<toku_db::SyncConflict> for FfiSyncConflict {
    fn from(c: toku_db::SyncConflict) -> Self {
        FfiSyncConflict {
            id: c.id,
            entity_type: c.entity_type,
            entity_id: c.entity_id,
            field_name: c.field_name,
            local_value: c.local_value,
            remote_value: c.remote_value,
            local_hlc: c.local_hlc,
            remote_hlc: c.remote_hlc,
            created_at: c.created_at,
        }
    }
}

/// Map a `"local"` / `"remote"` keep selector to [`toku_db::ConflictKeep`].
fn parse_conflict_keep(value: &str) -> Result<toku_db::ConflictKeep, TokuStatus> {
    match value {
        "local" => Ok(toku_db::ConflictKeep::Local),
        "remote" => Ok(toku_db::ConflictKeep::Remote),
        other => {
            set_last_error(&format!(
                "invalid keep value: {other:?} (expected \"local\" or \"remote\")"
            ));
            Err(TokuStatus::ErrorSync)
        }
    }
}

/// List unresolved sync conflicts awaiting user review, as a JSON array.
///
/// On success, writes the array to `*out_json`, which the caller must free with
/// `toku_free_string`. Returns an empty array when there are no conflicts.
///
/// # Safety
/// - `data_dir` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_conflicts(
    data_dir: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };

        match toku_sync_client::conflicts(Path::new(data_dir)) {
            Ok(conflicts) => {
                let mapped: Vec<FfiSyncConflict> =
                    conflicts.into_iter().map(FfiSyncConflict::from).collect();
                write_sync_json(&mapped, out_json)
            }
            Err(e) => {
                set_last_error(&format!("sync conflicts failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

/// Resolve a single sync conflict, keeping the local or remote value.
///
/// `keep` must be `"local"` or `"remote"`. On success, writes a JSON object
/// (`{ "resolved": bool }`) to `*out_json`, which the caller must free with
/// `toku_free_string`. `resolved` is `false` if the conflict was missing or
/// already resolved.
///
/// # Safety
/// - `data_dir`, `id`, and `keep` must be valid NUL-terminated UTF-8 strings.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_resolve_conflict(
    data_dir: *const c_char,
    id: *const c_char,
    keep: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let id = match unsafe { cstr_to_str(id) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let keep = match unsafe { cstr_to_str(keep) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let keep = match parse_conflict_keep(keep) {
            Ok(k) => k,
            Err(st) => return st,
        };

        match toku_sync_client::resolve_conflict(Path::new(data_dir), id, keep) {
            Ok(resolved) => write_sync_json(&serde_json::json!({ "resolved": resolved }), out_json),
            Err(e) => {
                set_last_error(&format!("sync resolve conflict failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

/// Resolve the listed sync conflicts (the ones shown to the user) with the same choice.
///
/// `ids_json` is a JSON array of conflict ids. Listed conflicts that changed since they were
/// shown (resolved, or replaced because the current value changed) are skipped, and conflicts
/// not listed are left alone. `keep` must be `"local"` or `"remote"`. On success, writes a JSON
/// object (`{ "resolved": N }`) to `*out_json`, which the caller must free with
/// `toku_free_string`.
///
/// # Safety
/// - `data_dir`, `ids_json`, and `keep` must be valid NUL-terminated UTF-8 strings.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_resolve_conflicts(
    data_dir: *const c_char,
    ids_json: *const c_char,
    keep: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();

        if out_json.is_null() {
            set_last_error("out_json pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        let data_dir = match unsafe { cstr_to_str(data_dir) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let ids_json = match unsafe { cstr_to_str(ids_json) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let ids: Vec<String> = match serde_json::from_str(ids_json) {
            Ok(ids) => ids,
            Err(e) => {
                set_last_error(&format!("invalid conflict ids: {e}"));
                return TokuStatus::ErrorInvalidArgument;
            }
        };
        let keep = match unsafe { cstr_to_str(keep) } {
            Ok(s) => s,
            Err(st) => return st,
        };
        let keep = match parse_conflict_keep(keep) {
            Ok(k) => k,
            Err(st) => return st,
        };

        match toku_sync_client::resolve_conflicts(Path::new(data_dir), &ids, keep) {
            Ok(count) => write_sync_json(&serde_json::json!({ "resolved": count }), out_json),
            Err(e) => {
                set_last_error(&format!("sync resolve conflicts failed: {e}"));
                TokuStatus::ErrorSync
            }
        }
    }))
}

// ── Stats helper ────────────────────────────────────────────────────────

/// Gather data and compute reading statistics — mirrors the web dashboard's logic.
fn gather_stats_for_ffi(
    repo: &BookRepository<'_>,
    year: Option<i32>,
) -> Result<toku_core::ReadingStats, String> {
    let books = repo.list_books().map_err(|e| e.to_string())?;
    let book_ids: Vec<String> = books.iter().map(|b| b.id.to_string()).collect();

    let sessions = match year {
        Some(y) => repo.list_reading_sessions_in_year(y),
        None => repo.list_reading_sessions(),
    }
    .map_err(|e| e.to_string())?;

    let currently_reading_details = repo
        .get_currently_reading_details()
        .map_err(|e| e.to_string())?;
    let currently_reading_input: Vec<CurrentlyReadingInput> = currently_reading_details
        .into_iter()
        .map(|(book, progress, authors)| {
            let author_name = authors
                .into_iter()
                .map(|(a, _)| a.name)
                .collect::<Vec<_>>()
                .join(", ");
            CurrentlyReadingInput {
                title: book.title,
                author: author_name,
                page_count: book.page_count,
                latest_progress: progress,
            }
        })
        .collect();

    let tag_counts = repo.list_tag_counts().map_err(|e| e.to_string())?;
    let author_counts = repo.list_author_book_counts().map_err(|e| e.to_string())?;

    let activity_dates = match year {
        Some(y) => repo.list_activity_dates_in_year(y),
        None => repo.list_activity_dates(),
    }
    .map_err(|e| e.to_string())?;

    let now = chrono::Utc::now();
    let today = chrono::Local::now().date_naive();
    let mood_tag_data = repo
        .get_mood_tags_for_books(&book_ids)
        .map_err(|e| e.to_string())?;

    let stats = compute_stats(StatsInput {
        books: &books,
        sessions: &sessions,
        currently_reading: &currently_reading_input,
        tag_counts: &tag_counts,
        author_counts: &author_counts,
        activity_dates: &activity_dates,
        now,
        today,
        mood_tag_data: &mood_tag_data,
    });

    Ok(stats)
}

/// Free a string that was allocated by a `toku_*` function. Passing null is a safe no-op.
///
/// # Safety
/// `s` must be a string pointer previously returned by a `toku_*` function, or null.
/// Do not pass strings from other allocators.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_free_string(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}

// ── Tests ───────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;
    use toku_core::EntityType;
    use toku_db::SyncRepository;

    fn open_memory_db() -> *mut TokuDb {
        register(Database::open_in_memory().unwrap())
    }

    /// Run `f` against a handle's database, holding its lock only for the call.
    fn with_test_db<R>(db: *mut TokuDb, f: impl FnOnce(&Database) -> R) -> R {
        let shared = lookup(db).ok().expect("live handle");
        let guard = lock(&shared);
        f(guard.as_ref().expect("open database"))
    }

    #[test]
    fn roundtrip_add_list_get() {
        let db = open_memory_db();

        // Add a book
        let title = CString::new("Dune").unwrap();
        let author = CString::new("Frank Herbert").unwrap();
        let mut out_id: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_add_book(db, title.as_ptr(), author.as_ptr(), &mut out_id) };
        assert!(matches!(status, TokuStatus::Ok));
        assert!(!out_id.is_null());

        let id_str = unsafe { CStr::from_ptr(out_id) }.to_str().unwrap();
        assert_eq!(id_str.len(), 36); // UUID format
        let id_copy = id_str.to_string();

        unsafe { toku_free_string(out_id) };

        // List books
        let mut out_json: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_list_books(db, &mut out_json) };
        assert!(matches!(status, TokuStatus::Ok));
        assert!(!out_json.is_null());

        let json = unsafe { CStr::from_ptr(out_json) }.to_str().unwrap();
        let books: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0]["title"], "Dune");
        assert_eq!(books[0]["authors"][0], "Frank Herbert");
        assert_eq!(books[0]["status"], "want-to-read");

        unsafe { toku_free_string(out_json) };

        // Get book by ID
        let id_cstr = CString::new(id_copy).unwrap();
        let mut out_book: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_get_book(db, id_cstr.as_ptr(), &mut out_book) };
        assert!(matches!(status, TokuStatus::Ok));
        assert!(!out_book.is_null());

        let book_json = unsafe { CStr::from_ptr(out_book) }.to_str().unwrap();
        let book: serde_json::Value = serde_json::from_str(book_json).unwrap();
        assert_eq!(book["title"], "Dune");
        assert_eq!(book["format"], "physical");

        unsafe { toku_free_string(out_book) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn add_book_without_author() {
        let db = open_memory_db();
        let title = CString::new("Untitled").unwrap();
        let mut out_id: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_add_book(db, title.as_ptr(), std::ptr::null(), &mut out_id) };
        assert!(matches!(status, TokuStatus::Ok));
        assert!(!out_id.is_null());

        // Verify no authors in JSON
        let mut out_json: *mut c_char = std::ptr::null_mut();
        unsafe { toku_list_books(db, &mut out_json) };
        let json = unsafe { CStr::from_ptr(out_json) }.to_str().unwrap();
        let books: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert!(books[0]["authors"].as_array().unwrap().is_empty());

        unsafe { toku_free_string(out_id) };
        unsafe { toku_free_string(out_json) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn utf8_roundtrip() {
        let db = open_memory_db();
        let title = CString::new("Gödelのプルーフ — «Доказательство»").unwrap();
        let author = CString::new("José García Márquez").unwrap();
        let mut out_id: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_add_book(db, title.as_ptr(), author.as_ptr(), &mut out_id) };
        assert!(matches!(status, TokuStatus::Ok));

        let mut out_json: *mut c_char = std::ptr::null_mut();
        unsafe { toku_list_books(db, &mut out_json) };
        let json = unsafe { CStr::from_ptr(out_json) }.to_str().unwrap();
        let books: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert_eq!(books[0]["title"], "Gödelのプルーフ — «Доказательство»");
        assert_eq!(books[0]["authors"][0], "José García Márquez");

        unsafe { toku_free_string(out_id) };
        unsafe { toku_free_string(out_json) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn null_pointer_safety() {
        // All functions should return ErrorNullPointer for null db handle
        let mut out: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_list_books(std::ptr::null_mut(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));
        assert!(out.is_null());

        let title = CString::new("Test").unwrap();
        let status = unsafe {
            toku_add_book(
                std::ptr::null_mut(),
                title.as_ptr(),
                std::ptr::null(),
                &mut out,
            )
        };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        let id = CString::new("00000000-0000-0000-0000-000000000000").unwrap();
        let status = unsafe { toku_get_book(std::ptr::null_mut(), id.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // Null title should fail
        let db = open_memory_db();
        let status = unsafe { toku_add_book(db, std::ptr::null(), std::ptr::null(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // toku_close with null is safe
        unsafe { toku_close(std::ptr::null_mut()) };

        // toku_free_string with null is safe
        unsafe { toku_free_string(std::ptr::null_mut()) };

        unsafe { toku_close(db) };
    }

    #[test]
    fn get_book_not_found() {
        let db = open_memory_db();
        let id = CString::new("01961234-5678-7000-8000-000000000000").unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_get_book(db, id.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNotFound));
        assert!(out.is_null());

        // Check last error message
        let err = unsafe { toku_last_error() };
        assert!(!err.is_null());
        let msg = unsafe { CStr::from_ptr(err) }.to_str().unwrap();
        assert!(msg.contains("not found"));

        unsafe { toku_close(db) };
    }

    #[test]
    fn invalid_uuid_format() {
        let db = open_memory_db();
        let id = CString::new("not-a-uuid").unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_get_book(db, id.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorInvalidUtf8));

        unsafe { toku_close(db) };
    }

    #[test]
    fn last_error_cleared_on_success() {
        let db = open_memory_db();

        // Cause an error
        let id = CString::new("not-a-uuid").unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        unsafe { toku_get_book(db, id.as_ptr(), &mut out) };

        let err = unsafe { toku_last_error() };
        assert!(!err.is_null());

        // Successful call clears error
        let title = CString::new("Test").unwrap();
        unsafe { toku_add_book(db, title.as_ptr(), std::ptr::null(), &mut out) };

        let err = unsafe { toku_last_error() };
        assert!(err.is_null());

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    // Helper: add a book and return its UUID string
    fn add_test_book(db: *mut TokuDb, title: &str, author: Option<&str>) -> String {
        let title_c = CString::new(title).unwrap();
        let author_c = author.map(|a| CString::new(a).unwrap());
        let mut out_id: *mut c_char = std::ptr::null_mut();

        let status = unsafe {
            toku_add_book(
                db,
                title_c.as_ptr(),
                author_c.as_ref().map_or(std::ptr::null(), |a| a.as_ptr()),
                &mut out_id,
            )
        };
        assert!(matches!(status, TokuStatus::Ok));

        let id = unsafe { CStr::from_ptr(out_id) }
            .to_str()
            .unwrap()
            .to_string();
        unsafe { toku_free_string(out_id) };
        id
    }

    #[test]
    fn delete_book_success() {
        let db = open_memory_db();
        let id = add_test_book(db, "To Delete", Some("Author"));
        let id_c = CString::new(id).unwrap();

        let status = unsafe { toku_delete_book(db, id_c.as_ptr()) };
        assert!(matches!(status, TokuStatus::Ok));

        // Verify it's gone
        let mut out: *mut c_char = std::ptr::null_mut();
        unsafe { toku_list_books(db, &mut out) };
        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let books: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert!(books.is_empty());

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn delete_book_not_found() {
        let db = open_memory_db();
        let id = CString::new("01961234-5678-7000-8000-000000000000").unwrap();

        let status = unsafe { toku_delete_book(db, id.as_ptr()) };
        assert!(matches!(status, TokuStatus::ErrorNotFound));

        unsafe { toku_close(db) };
    }

    #[test]
    fn update_status_success() {
        let db = open_memory_db();
        let id = add_test_book(db, "Status Test", None);
        let id_c = CString::new(id.clone()).unwrap();
        let status_c = CString::new("reading").unwrap();

        let result = unsafe { toku_update_book_status(db, id_c.as_ptr(), status_c.as_ptr()) };
        assert!(matches!(result, TokuStatus::Ok));

        // Verify the status changed
        let mut out: *mut c_char = std::ptr::null_mut();
        let id_c2 = CString::new(id).unwrap();
        unsafe { toku_get_book(db, id_c2.as_ptr(), &mut out) };
        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let book: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(book["status"], "reading");

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn update_status_invalid() {
        let db = open_memory_db();
        let id = add_test_book(db, "Bad Status", None);
        let id_c = CString::new(id).unwrap();
        let status_c = CString::new("invalid-status").unwrap();

        let result = unsafe { toku_update_book_status(db, id_c.as_ptr(), status_c.as_ptr()) };
        assert!(matches!(result, TokuStatus::ErrorInvalidUtf8));

        unsafe { toku_close(db) };
    }

    #[test]
    fn update_rating_success() {
        let db = open_memory_db();
        let id = add_test_book(db, "Rating Test", None);
        let id_c = CString::new(id.clone()).unwrap();

        let result = unsafe { toku_update_book_rating(db, id_c.as_ptr(), 8) };
        assert!(matches!(result, TokuStatus::Ok));

        // Verify the rating changed
        let mut out: *mut c_char = std::ptr::null_mut();
        let id_c2 = CString::new(id).unwrap();
        unsafe { toku_get_book(db, id_c2.as_ptr(), &mut out) };
        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let book: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(book["rating"], 8);

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn update_rating_out_of_range() {
        let db = open_memory_db();
        let id = add_test_book(db, "Bad Rating", None);
        let id_c = CString::new(id).unwrap();

        let result = unsafe { toku_update_book_rating(db, id_c.as_ptr(), 11) };
        assert!(matches!(result, TokuStatus::ErrorInvalidUtf8));

        let result = unsafe { toku_update_book_rating(db, id_c.as_ptr(), -2) };
        assert!(matches!(result, TokuStatus::ErrorInvalidUtf8));

        unsafe { toku_close(db) };
    }

    fn status_of(db: *mut TokuDb, id: &str) -> String {
        let id_c = CString::new(id).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_get_book_detail(db, id_c.as_ptr(), &mut out) },
            TokuStatus::Ok
        ));
        let v: serde_json::Value =
            serde_json::from_str(unsafe { CStr::from_ptr(out) }.to_str().unwrap()).unwrap();
        unsafe { toku_free_string(out) };
        v["status"].as_str().unwrap().to_string()
    }

    fn last_error() -> String {
        unsafe { CStr::from_ptr(toku_last_error()) }
            .to_str()
            .unwrap()
            .to_string()
    }

    /// R-08 through the C ABI: start, log, finish with rating and note, then the history.
    #[test]
    fn reading_start_progress_finish_and_delete() {
        let db = open_memory_db();
        let id = add_test_book(db, "Tracked", None);
        let id_c = CString::new(id.clone()).unwrap();

        let started = CString::new("2026-01-02T12:00:00Z").unwrap();
        assert!(matches!(
            unsafe { toku_start_reading(db, id_c.as_ptr(), started.as_ptr()) },
            TokuStatus::Ok
        ));
        assert_eq!(status_of(db, &id), "reading");

        let minutes = CString::new("duration").unwrap();
        assert!(matches!(
            unsafe { toku_log_progress(db, id_c.as_ptr(), minutes.as_ptr(), 95) },
            TokuStatus::Ok
        ));

        // Progress was logged today, so the reading finishes today (a backdated finish before
        // that progress would be rejected).
        let note = CString::new("Great ending.").unwrap();
        assert!(matches!(
            unsafe { toku_finish_reading(db, id_c.as_ptr(), std::ptr::null(), 9, note.as_ptr()) },
            TokuStatus::Ok
        ));

        let mut out: *mut c_char = std::ptr::null_mut();
        let detail = json_of(
            unsafe { toku_get_book_detail(db, id_c.as_ptr(), &mut out) },
            out,
        );
        assert_eq!(detail["status"], "read");
        assert_eq!(detail["rating"], 9);
        assert_eq!(
            detail["available_transitions"],
            serde_json::json!(["reading"])
        );
        let session = &detail["sessions"][0];
        assert!(
            session["started_at"]
                .as_str()
                .unwrap()
                .starts_with("2026-01-02")
        );
        let today = chrono::Utc::now().date_naive().to_string();
        assert!(session["finished_at"].as_str().unwrap().starts_with(&today));
        assert_eq!(session["rating"], 9);
        assert_eq!(session["notes"], "Great ending.");
        let entry = &detail["recent_progress"][0];
        assert_eq!(entry["progress_type"], "duration");
        assert_eq!(entry["session_id"], session["id"]);

        let entry_id = CString::new(entry["id"].as_str().unwrap()).unwrap();
        assert!(matches!(
            unsafe { toku_delete_progress(db, entry_id.as_ptr()) },
            TokuStatus::Ok
        ));
        assert!(matches!(
            unsafe { toku_delete_progress(db, entry_id.as_ptr()) },
            TokuStatus::ErrorNotFound
        ));
        unsafe { toku_close(db) };
    }

    /// A read imported without a start date (Goodreads' Date Read, ADR-018) reaches the app with
    /// `started_at: null` and its finish date.
    #[test]
    fn book_detail_session_without_start_has_null_started_at() {
        let db = open_memory_db();
        let id = add_test_book(db, "Imported", None);
        with_test_db(db, |d| {
            d.conn
                .execute(
                    "INSERT INTO reading_sessions (id, book_id, started_at, finished_at, created_at)
                     VALUES ('01972123-abcd-7000-8000-0000000000a1', ?1, NULL, '2024-03-15T12:00:00+00:00',
                             '2024-03-15T12:00:00+00:00')",
                    [&id],
                )
                .unwrap();
        });
        let id_c = CString::new(id).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let detail = json_of(
            unsafe { toku_get_book_detail(db, id_c.as_ptr(), &mut out) },
            out,
        );
        let session = &detail["sessions"][0];
        assert!(session["started_at"].is_null(), "{session}");
        assert_eq!(session["finished_at"], "2024-03-15T12:00:00+00:00");
        unsafe { toku_close(db) };
    }

    #[test]
    fn reading_rejections_are_invalid_arguments_with_messages() {
        let db = open_memory_db();
        let id = add_test_book(db, "Unread", None);
        let id_c = CString::new(id.clone()).unwrap();

        // Want to Read can't jump to Read or On Hold, and there is nothing to log yet.
        let read = CString::new("read").unwrap();
        assert!(matches!(
            unsafe { toku_update_book_status(db, id_c.as_ptr(), read.as_ptr()) },
            TokuStatus::ErrorInvalidArgument
        ));
        assert!(
            last_error().contains("can't be marked Read"),
            "{}",
            last_error()
        );
        assert!(matches!(
            unsafe {
                toku_finish_reading(db, id_c.as_ptr(), std::ptr::null(), -1, std::ptr::null())
            },
            TokuStatus::ErrorInvalidArgument
        ));
        let page = CString::new("page").unwrap();
        assert!(matches!(
            unsafe { toku_log_progress(db, id_c.as_ptr(), page.as_ptr(), 3) },
            TokuStatus::ErrorInvalidArgument
        ));
        assert!(last_error().contains("while reading"));

        let bad_date = CString::new("yesterday").unwrap();
        assert!(matches!(
            unsafe { toku_start_reading(db, id_c.as_ptr(), bad_date.as_ptr()) },
            TokuStatus::ErrorInvalidArgument
        ));
        assert_eq!(status_of(db, &id), "want-to-read", "nothing changed");

        // The generic status call follows the same rules: Reading starts a reading.
        let reading = CString::new("reading").unwrap();
        assert!(matches!(
            unsafe { toku_update_book_status(db, id_c.as_ptr(), reading.as_ptr()) },
            TokuStatus::Ok
        ));
        let mut out: *mut c_char = std::ptr::null_mut();
        let detail = json_of(
            unsafe { toku_get_book_detail(db, id_c.as_ptr(), &mut out) },
            out,
        );
        assert_eq!(detail["sessions"].as_array().unwrap().len(), 1);
        let rating_too_high = 11;
        assert!(matches!(
            unsafe {
                toku_finish_reading(
                    db,
                    id_c.as_ptr(),
                    std::ptr::null(),
                    rating_too_high,
                    std::ptr::null(),
                )
            },
            TokuStatus::ErrorInvalidArgument
        ));
        unsafe { toku_close(db) };
    }

    #[test]
    fn log_progress_success() {
        let db = open_memory_db();
        let id = add_test_book(db, "Progress Test", None);
        let id_c = CString::new(id.clone()).unwrap();
        let type_c = CString::new("page").unwrap();

        assert!(matches!(
            unsafe { toku_start_reading(db, id_c.as_ptr(), std::ptr::null()) },
            TokuStatus::Ok
        ));
        let result = unsafe { toku_log_progress(db, id_c.as_ptr(), type_c.as_ptr(), 42) };
        assert!(matches!(result, TokuStatus::Ok));

        // Verify the entry was persisted.
        let book_uuid = uuid::Uuid::parse_str(&id).unwrap();
        let log = with_test_db(db, |d| {
            BookRepository::new(d).get_reading_log(&book_uuid).unwrap()
        });
        assert_eq!(log.len(), 1);
        assert_eq!(log[0].value, 42);
        assert_eq!(log[0].progress_type, ProgressType::Page);

        unsafe { toku_close(db) };
    }

    #[test]
    fn log_progress_book_not_found() {
        let db = open_memory_db();
        let id = CString::new("01961234-5678-7000-8000-000000000000").unwrap();
        let type_c = CString::new("page").unwrap();

        let result = unsafe { toku_log_progress(db, id.as_ptr(), type_c.as_ptr(), 10) };
        assert!(matches!(result, TokuStatus::ErrorNotFound));

        unsafe { toku_close(db) };
    }

    #[test]
    fn log_progress_invalid_type() {
        let db = open_memory_db();
        let id = add_test_book(db, "Bad Type", None);
        let id_c = CString::new(id).unwrap();
        let type_c = CString::new("banana").unwrap();

        let result = unsafe { toku_log_progress(db, id_c.as_ptr(), type_c.as_ptr(), 10) };
        assert!(matches!(result, TokuStatus::ErrorInvalidUtf8));

        unsafe { toku_close(db) };
    }

    #[test]
    fn log_progress_percent_out_of_range() {
        let db = open_memory_db();
        let id = add_test_book(db, "Bad Percent", None);
        let id_c = CString::new(id).unwrap();
        let type_c = CString::new("percent").unwrap();

        assert!(matches!(
            unsafe { toku_start_reading(db, id_c.as_ptr(), std::ptr::null()) },
            TokuStatus::Ok
        ));
        let result = unsafe { toku_log_progress(db, id_c.as_ptr(), type_c.as_ptr(), 150) };
        assert!(matches!(result, TokuStatus::ErrorInvalidArgument));

        unsafe { toku_close(db) };
    }

    #[test]
    fn log_progress_emits_sync_op_when_device_configured() {
        let db = open_memory_db();
        let id = add_test_book(db, "Sync Progress", None);

        // Configure a device so mutations record ops.
        with_test_db(db, |d| {
            SyncRepository::new(d)
                .get_or_create_device("test-device")
                .unwrap()
        });

        let id_c = CString::new(id).unwrap();
        let type_c = CString::new("page").unwrap();
        assert!(matches!(
            unsafe { toku_start_reading(db, id_c.as_ptr(), std::ptr::null()) },
            TokuStatus::Ok
        ));
        let result = unsafe { toku_log_progress(db, id_c.as_ptr(), type_c.as_ptr(), 30) };
        assert!(matches!(result, TokuStatus::Ok));

        let ops = with_test_db(db, |d| SyncRepository::new(d).get_unpushed_ops().unwrap());
        assert!(
            ops.iter().any(|op| op.entity_type == EntityType::Progress),
            "expected a progress sync op to be recorded"
        );

        unsafe { toku_close(db) };
    }

    #[test]
    fn update_status_emits_sync_op_when_device_configured() {
        let db = open_memory_db();
        let id = add_test_book(db, "Sync Status", None);

        with_test_db(db, |d| {
            SyncRepository::new(d)
                .get_or_create_device("test-device")
                .unwrap()
        });

        let id_c = CString::new(id).unwrap();
        let status_c = CString::new("reading").unwrap();
        let result = unsafe { toku_update_book_status(db, id_c.as_ptr(), status_c.as_ptr()) };
        assert!(matches!(result, TokuStatus::Ok));

        let ops = with_test_db(db, |d| SyncRepository::new(d).get_unpushed_ops().unwrap());
        assert!(
            ops.iter().any(|op| op.entity_type == EntityType::Book),
            "expected a book sync op to be recorded"
        );

        unsafe { toku_close(db) };
    }

    /// Parity: an FFI status update must emit an op with byte-identical fields
    /// to the equivalent direct `BookRepository` (CLI) call. Both go through the
    /// same repo choke-point, so this guards against future divergence.
    #[test]
    fn ffi_status_op_matches_repo_op() {
        use toku_core::OpType;

        fn update_op_fields<F: FnOnce(*mut TokuDb, &str)>(mutate: F) -> Option<serde_json::Value> {
            let db = open_memory_db();
            let id = add_test_book(db, "Parity", None);
            with_test_db(db, |d| {
                SyncRepository::new(d).get_or_create_device("dev").unwrap()
            });
            mutate(db, &id);
            let ops = with_test_db(db, |d| SyncRepository::new(d).get_unpushed_ops().unwrap());
            let fields = ops
                .into_iter()
                .find(|op| op.entity_type == EntityType::Book && op.op_type == OpType::Update)
                .expect("a Book Update op")
                .fields;
            unsafe { toku_close(db) };
            fields
        }

        // FFI path: go through the C ABI entry point.
        let ffi_fields = update_op_fields(|db, id| {
            let id_c = CString::new(id).unwrap();
            let status_c = CString::new("reading").unwrap();
            let r = unsafe { toku_update_book_status(db, id_c.as_ptr(), status_c.as_ptr()) };
            assert!(matches!(r, TokuStatus::Ok));
        });

        // CLI-equivalent path: call the repository method directly.
        let repo_fields = update_op_fields(|db, id| {
            let uuid = uuid::Uuid::parse_str(id).unwrap();
            assert!(with_test_db(db, |d| {
                BookRepository::new(d)
                    .update_book_status(&uuid, ReadingStatus::Reading)
                    .unwrap()
            }));
        });

        assert_eq!(
            ffi_fields, repo_fields,
            "FFI status op fields must match the repo/CLI op fields exactly"
        );
    }

    #[test]
    fn log_progress_without_device_records_no_op() {
        let db = open_memory_db();
        let id = add_test_book(db, "No Device", None);
        let id_c = CString::new(id).unwrap();
        let type_c = CString::new("page").unwrap();

        // No device configured — the write succeeds but no op is recorded.
        assert!(matches!(
            unsafe { toku_start_reading(db, id_c.as_ptr(), std::ptr::null()) },
            TokuStatus::Ok
        ));
        let result = unsafe { toku_log_progress(db, id_c.as_ptr(), type_c.as_ptr(), 15) };
        assert!(matches!(result, TokuStatus::Ok));

        let unpushed = with_test_db(db, |d| SyncRepository::new(d).count_unpushed_ops().unwrap());
        assert_eq!(unpushed, 0);

        unsafe { toku_close(db) };
    }

    #[test]
    fn search_books_returns_results() {
        let db = open_memory_db();
        add_test_book(db, "Dune Messiah", Some("Frank Herbert"));
        add_test_book(db, "Foundation", Some("Isaac Asimov"));

        let query = CString::new("Dune").unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_search_books(db, query.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::Ok));

        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let books: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert_eq!(books.len(), 1);
        assert_eq!(books[0]["title"], "Dune Messiah");

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn get_stats_returns_json() {
        let db = open_memory_db();
        add_test_book(db, "Stats Book", None);

        let mut out: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_get_stats(db, 0, &mut out) };
        assert!(matches!(status, TokuStatus::Ok));

        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let stats: serde_json::Value = serde_json::from_str(json).unwrap();
        assert!(stats.get("total_books").is_some());

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    /// R-10 with imported history (#293, SC-002): the Goodreads fixture's read dates become
    /// finishes in their UTC year and month, one per valid Date Read.
    #[test]
    fn goodreads_import_feeds_year_and_month_stats() {
        let db = open_memory_db();
        let fixture = CString::new(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../toku-import/tests/fixtures/goodreads/export.csv"
        ))
        .unwrap();
        let (status, report) = import_with(db, &fixture, false, std::ptr::null());
        assert!(matches!(status, TokuStatus::Ok), "{report}");
        assert_eq!(report["imported"], 8);

        let stats_for = |year: i32| {
            let mut out: *mut c_char = std::ptr::null_mut();
            json_of(unsafe { toku_get_stats(db, year, &mut out) }, out)
        };
        let months = |stats: &serde_json::Value| -> Vec<(i64, i64)> {
            stats["monthly_finished"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["count"].as_i64().unwrap() > 0)
                .map(|m| (m["month"].as_i64().unwrap(), m["count"].as_i64().unwrap()))
                .collect()
        };

        let y2024 = stats_for(2024);
        assert_eq!(y2024["period_finishes"], 5, "{y2024}");
        assert_eq!(months(&y2024), [(1, 1), (3, 1), (4, 1), (6, 1), (8, 1)]);
        let y2023 = stats_for(2023);
        assert_eq!(y2023["period_finishes"], 1, "{y2023}");
        assert_eq!(months(&y2023), [(12, 1)]);
        unsafe { toku_close(db) };
    }

    #[test]
    fn list_tags_empty() {
        let db = open_memory_db();
        let mut out: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_list_tags(db, &mut out) };
        assert!(matches!(status, TokuStatus::Ok));

        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let tags: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert!(tags.is_empty());

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn list_shelves_empty() {
        let db = open_memory_db();
        let mut out: *mut c_char = std::ptr::null_mut();

        let status = unsafe { toku_list_shelves(db, &mut out) };
        assert!(matches!(status, TokuStatus::Ok));

        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let shelves: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert!(shelves.is_empty());

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    fn json_of(status: TokuStatus, out: *mut c_char) -> serde_json::Value {
        assert!(matches!(status, TokuStatus::Ok), "{:?}", unsafe {
            CStr::from_ptr(toku_last_error())
        });
        let v = serde_json::from_str(unsafe { CStr::from_ptr(out) }.to_str().unwrap()).unwrap();
        unsafe { toku_free_string(out) };
        v
    }

    /// The demo fixture through the FFI: R-10 numbers for this year and all time, the paged
    /// query, and the detail.
    #[test]
    fn demo_library_stats_query_and_detail() {
        use chrono::Datelike;
        let dir = tempfile::tempdir().unwrap();
        let path = CString::new(dir.path().join("library.db").to_str().unwrap()).unwrap();
        assert!(matches!(
            unsafe { toku_create_demo_library(path.as_ptr()) },
            TokuStatus::Ok
        ));
        assert!(matches!(
            unsafe { toku_create_demo_library(path.as_ptr()) },
            TokuStatus::ErrorDb
        ));
        let mut db: *mut TokuDb = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_open_existing(path.as_ptr(), &mut db) },
            TokuStatus::Ok
        ));

        let year = chrono::Utc::now().year();
        let mut out: *mut c_char = std::ptr::null_mut();
        let this_year = json_of(unsafe { toku_get_stats(db, year, &mut out) }, out);
        assert_eq!(this_year["period_finishes"], 2);
        assert_eq!(this_year["period_finished_pages"], 1792);
        let months: Vec<(i64, i64)> = this_year["monthly_finished"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| (m["month"].as_i64().unwrap(), m["count"].as_i64().unwrap()))
            .collect();
        assert_eq!(months, [(1, 1), (2, 0), (3, 1)]);

        let all_time = json_of(unsafe { toku_get_stats(db, 0, &mut out) }, out);
        assert_eq!(all_time["books_read"], 3);
        assert_eq!(all_time["total_pages_read"], 1325);
        assert_eq!(all_time["period_finishes"], 3);
        assert_eq!(all_time["period_finished_pages"], 1921);
        assert_eq!(all_time["total_books"], 129);

        let query = CString::new(r#"{"text":"gibson","shelf":"Favorites"}"#).unwrap();
        let page = json_of(
            unsafe { toku_query_books(db, query.as_ptr(), &mut out) },
            out,
        );
        assert_eq!(page["total"], 1);
        assert_eq!(page["books"][0]["title"], "Neuromancer");
        assert_eq!(page["books"][0]["authors"][0], "William Gibson");
        let bad = CString::new("not json").unwrap();
        assert!(matches!(
            unsafe { toku_query_books(db, bad.as_ptr(), &mut out) },
            TokuStatus::ErrorDb
        ));

        let query = CString::new(r#"{"text":"dune"}"#).unwrap();
        let page = json_of(
            unsafe { toku_query_books(db, query.as_ptr(), &mut out) },
            out,
        );
        let id = CString::new(page["books"][0]["id"].as_str().unwrap()).unwrap();
        let detail = json_of(
            unsafe { toku_get_book_detail(db, id.as_ptr(), &mut out) },
            out,
        );
        assert_eq!(detail["title"], "Dune");
        assert_eq!(detail["status"], "read");
        assert_eq!(detail["isbns"][0], "9780441172719");
        assert_eq!(detail["sessions"].as_array().unwrap().len(), 2);

        let shelves = json_of(unsafe { toku_list_shelves(db, &mut out) }, out);
        assert_eq!(shelves[1]["name"], "Long reads");
        assert_eq!(shelves[1]["book_count"], 2);

        let missing = CString::new(uuid::Uuid::now_v7().to_string()).unwrap();
        assert!(matches!(
            unsafe { toku_get_book_detail(db, missing.as_ptr(), &mut out) },
            TokuStatus::ErrorNotFound
        ));
        unsafe { toku_close(db) };
    }

    #[test]
    fn open_existing_never_creates_a_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let mut db: *mut TokuDb = std::ptr::null_mut();

        let status = unsafe { toku_open_existing(c_path.as_ptr(), &mut db) };
        assert!(matches!(status, TokuStatus::ErrorNotFound));
        assert!(db.is_null());
        assert!(!path.exists());

        let mut json: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_inspect_library(c_path.as_ptr(), &mut json) };
        assert!(matches!(status, TokuStatus::ErrorNotFound));
        assert!(!path.exists());
    }

    /// The Mac app inspects the beta's library, which an earlier build made with `refinery`,
    /// before moving it in (R-14): the check reads its step without changing it.
    #[test]
    fn inspect_reads_a_library_made_by_refinery() {
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../toku-db/tests/fixtures/refinery-v10.db");
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        std::fs::copy(src, &path).unwrap();
        let before = std::fs::read(&path).unwrap();
        let c_path = CString::new(path.to_str().unwrap()).unwrap();

        let mut json: *mut c_char = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_inspect_library(c_path.as_ptr(), &mut json) },
            TokuStatus::Ok
        ));
        let report: serde_json::Value =
            serde_json::from_str(unsafe { CStr::from_ptr(json) }.to_str().unwrap()).unwrap();
        unsafe { toku_free_string(json) };
        assert_eq!(report["is_toku_library"], true);
        assert_eq!(report["schema_version"], 10);
        assert_eq!(report["current_schema_version"], 27);
        assert_eq!(report["counts"]["books"], 2);
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    #[test]
    fn inspect_compact_and_reopen_a_library() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let mut db: *mut TokuDb = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_open(c_path.as_ptr(), &mut db) },
            TokuStatus::Ok
        ));
        let title = CString::new("Kept").unwrap();
        let mut id: *mut c_char = std::ptr::null_mut();
        unsafe { toku_add_book(db, title.as_ptr(), std::ptr::null(), &mut id) };
        unsafe { toku_free_string(id) };
        unsafe { toku_close(db) };

        let copy = dir.path().join("copy.db");
        let c_copy = CString::new(copy.to_str().unwrap()).unwrap();
        assert!(matches!(
            unsafe { toku_compact_copy(c_path.as_ptr(), c_copy.as_ptr()) },
            TokuStatus::Ok
        ));
        assert!(matches!(
            unsafe { toku_normalize_library(c_path.as_ptr()) },
            TokuStatus::Ok
        ));

        let mut json: *mut c_char = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_inspect_library(c_copy.as_ptr(), &mut json) },
            TokuStatus::Ok
        ));
        let report: serde_json::Value =
            serde_json::from_str(unsafe { CStr::from_ptr(json) }.to_str().unwrap()).unwrap();
        unsafe { toku_free_string(json) };
        assert_eq!(report["is_toku_library"], true);
        assert_eq!(report["counts"]["books"], 1);
        assert_eq!(report["integrity_problems"].as_array().unwrap().len(), 0);

        let mut reopened: *mut TokuDb = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_open_existing(c_copy.as_ptr(), &mut reopened) },
            TokuStatus::Ok
        ));
        unsafe { toku_close(reopened) };
    }

    #[test]
    fn get_book_tags_not_found() {
        let db = open_memory_db();
        let id = CString::new("01961234-5678-7000-8000-000000000000").unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();

        // Tags for non-existent book returns empty array (not error)
        let status = unsafe { toku_get_book_tags(db, id.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::Ok));

        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap();
        let tags: Vec<serde_json::Value> = serde_json::from_str(json).unwrap();
        assert!(tags.is_empty());

        unsafe { toku_free_string(out) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn null_pointer_new_functions() {
        let mut out: *mut c_char = std::ptr::null_mut();

        // delete_book with null db
        let id = CString::new("01961234-5678-7000-8000-000000000000").unwrap();
        let status = unsafe { toku_delete_book(std::ptr::null_mut(), id.as_ptr()) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // update_status with null db
        let status_c = CString::new("reading").unwrap();
        let status = unsafe {
            toku_update_book_status(std::ptr::null_mut(), id.as_ptr(), status_c.as_ptr())
        };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // update_rating with null db
        let status = unsafe { toku_update_book_rating(std::ptr::null_mut(), id.as_ptr(), 5) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // search_books with null db
        let query = CString::new("test").unwrap();
        let status = unsafe { toku_search_books(std::ptr::null_mut(), query.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // get_stats with null db
        let status = unsafe { toku_get_stats(std::ptr::null_mut(), 0, &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // list_tags with null db
        let status = unsafe { toku_list_tags(std::ptr::null_mut(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        // list_shelves with null db
        let status = unsafe { toku_list_shelves(std::ptr::null_mut(), &mut out) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));
    }

    #[test]
    fn parse_conflict_keep_accepts_local_and_remote() {
        assert_eq!(
            parse_conflict_keep("local").ok(),
            Some(toku_db::ConflictKeep::Local)
        );
        assert_eq!(
            parse_conflict_keep("remote").ok(),
            Some(toku_db::ConflictKeep::Remote)
        );
    }

    #[test]
    fn parse_conflict_keep_rejects_invalid() {
        let err = parse_conflict_keep("sideways");
        assert!(matches!(err, Err(TokuStatus::ErrorSync)));
        let msg = unsafe { CStr::from_ptr(toku_last_error()) }
            .to_str()
            .unwrap();
        assert!(msg.contains("invalid keep value"));
    }

    #[test]
    fn sync_conflict_ffi_null_out_json_is_rejected() {
        let dir = CString::new("/tmp/toku-nonexistent").unwrap();
        let keep = CString::new("local").unwrap();
        let id = CString::new("abc").unwrap();

        let status = unsafe { toku_sync_conflicts(dir.as_ptr(), std::ptr::null_mut()) };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        let status = unsafe {
            toku_sync_resolve_conflict(
                dir.as_ptr(),
                id.as_ptr(),
                keep.as_ptr(),
                std::ptr::null_mut(),
            )
        };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));

        let ids = CString::new("[]").unwrap();
        let status = unsafe {
            toku_sync_resolve_conflicts(
                dir.as_ptr(),
                ids.as_ptr(),
                keep.as_ptr(),
                std::ptr::null_mut(),
            )
        };
        assert!(matches!(status, TokuStatus::ErrorNullPointer));
    }

    // ── Handle ownership, threading, and panic safety (#264) ────────────

    fn try_add_book(db: *mut TokuDb, title: &str) -> TokuStatus {
        let title_c = CString::new(title).unwrap();
        let mut out_id: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_add_book(db, title_c.as_ptr(), std::ptr::null(), &mut out_id) };
        unsafe { toku_free_string(out_id) };
        status
    }

    fn try_list_books(db: *mut TokuDb) -> (TokuStatus, usize) {
        let mut out_json: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_list_books(db, &mut out_json) };
        let count = if out_json.is_null() {
            0
        } else {
            let json = unsafe { CStr::from_ptr(out_json) }.to_str().unwrap();
            serde_json::from_str::<Vec<serde_json::Value>>(json)
                .unwrap()
                .len()
        };
        unsafe { toku_free_string(out_json) };
        (status, count)
    }

    /// A file-backed library, so tests exercise real SQLite I/O.
    fn open_file_db(dir: &tempfile::TempDir) -> *mut TokuDb {
        let path = CString::new(dir.path().join("toku.db").to_str().unwrap()).unwrap();
        let mut db: *mut TokuDb = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_open(path.as_ptr(), &mut db) },
            TokuStatus::Ok
        ));
        db
    }

    #[test]
    fn one_handle_shared_across_threads() {
        let dir = tempfile::TempDir::new().unwrap();
        let token = open_file_db(&dir) as usize;
        let threads: Vec<_> = (0..8)
            .map(|t| {
                std::thread::spawn(move || {
                    let db = token as *mut TokuDb;
                    for i in 0..25 {
                        assert!(matches!(
                            try_add_book(db, &format!("t{t}-{i}")),
                            TokuStatus::Ok
                        ));
                        assert!(matches!(try_list_books(db).0, TokuStatus::Ok));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let db = token as *mut TokuDb;
        assert_eq!(try_list_books(db).into_eq(), (TokuStatus::Ok as i32, 200));
        unsafe { toku_close(db) };
    }

    #[test]
    fn close_races_with_in_flight_calls() {
        for _ in 0..20 {
            let dir = tempfile::TempDir::new().unwrap();
            let token = open_file_db(&dir) as usize;
            let workers: Vec<_> = (0..4)
                .map(|t| {
                    std::thread::spawn(move || {
                        let db = token as *mut TokuDb;
                        let mut i = 0;
                        loop {
                            let status = if i % 2 == 0 {
                                try_add_book(db, &format!("w{t}-{i}"))
                            } else {
                                try_list_books(db).0
                            };
                            match status {
                                TokuStatus::Ok => i += 1,
                                TokuStatus::ErrorClosed => return i,
                                other => panic!("unexpected status {}", other as i32),
                            }
                        }
                    })
                })
                .collect();
            std::thread::sleep(std::time::Duration::from_millis(5));
            unsafe { toku_close(token as *mut TokuDb) };
            for w in workers {
                w.join().unwrap();
            }
            assert!(matches!(
                try_list_books(token as *mut TokuDb).0,
                TokuStatus::ErrorClosed
            ));
        }
    }

    #[test]
    fn close_waits_for_the_in_flight_call() {
        use std::sync::atomic::AtomicBool;

        let db = open_memory_db();
        let token = db as usize;
        let started = Arc::new(AtomicBool::new(false));
        let finished = Arc::new(AtomicBool::new(false));
        let (s, f) = (Arc::clone(&started), Arc::clone(&finished));
        let worker = std::thread::spawn(move || {
            ffi_guard(AssertUnwindSafe(|| {
                acquire_db!(token as *mut TokuDb => _handle);
                s.store(true, Ordering::SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(200));
                f.store(true, Ordering::SeqCst);
                TokuStatus::Ok
            }))
        });
        while !started.load(Ordering::SeqCst) {
            std::thread::yield_now();
        }
        unsafe { toku_close(db) };
        assert!(
            finished.load(Ordering::SeqCst),
            "toku_close returned before the in-flight call finished"
        );
        assert!(matches!(worker.join().unwrap(), TokuStatus::Ok));
        assert!(matches!(try_list_books(db).0, TokuStatus::ErrorClosed));
    }

    #[test]
    fn closed_unknown_and_null_handles_fail_cleanly() {
        let db = open_memory_db();
        unsafe { toku_close(db) };
        unsafe { toku_close(db) }; // double close is a no-op
        assert!(matches!(try_add_book(db, "late"), TokuStatus::ErrorClosed));
        let msg = unsafe { CStr::from_ptr(toku_last_error()) }
            .to_str()
            .unwrap();
        assert!(msg.contains("closed"), "got: {msg}");

        let bogus = usize::MAX as *mut TokuDb;
        assert!(matches!(try_list_books(bogus).0, TokuStatus::ErrorClosed));
        unsafe { toku_close(bogus) };

        assert!(matches!(
            try_list_books(std::ptr::null_mut()).0,
            TokuStatus::ErrorNullPointer
        ));
        unsafe { toku_close(std::ptr::null_mut()) };
    }

    #[test]
    fn handles_are_never_reused() {
        let first = open_memory_db();
        unsafe { toku_close(first) };
        let second = open_memory_db();
        assert_ne!(first as usize, second as usize);
        assert!(matches!(try_list_books(first).0, TokuStatus::ErrorClosed));
        assert!(matches!(try_list_books(second).0, TokuStatus::Ok));
        unsafe { toku_close(second) };
    }

    #[test]
    fn forced_panic_returns_error_status() {
        let status = ffi_guard(|| -> TokuStatus { panic!("forced test panic") });
        assert!(matches!(status, TokuStatus::ErrorPanic));
        let msg = unsafe { CStr::from_ptr(toku_last_error()) }
            .to_str()
            .unwrap();
        assert!(msg.contains("panic"), "got: {msg}");
    }

    #[test]
    fn panic_while_holding_the_handle_lock_does_not_poison_it() {
        let db = open_memory_db();
        add_test_book(db, "Before", None);
        let status = ffi_guard(AssertUnwindSafe(|| {
            acquire_db!(db => _handle);
            panic!("forced panic while holding the lock");
        }));
        assert!(matches!(status, TokuStatus::ErrorPanic));
        assert_eq!(try_list_books(db).into_eq(), (TokuStatus::Ok as i32, 1));
        assert!(matches!(try_add_book(db, "After"), TokuStatus::Ok));
        unsafe { toku_close(db) };
    }

    /// Locking an encrypted library = closing its handle: in-flight work finishes, later
    /// calls fail, and reopening needs the key again.
    #[cfg(feature = "sqlcipher")]
    #[test]
    fn encrypted_handle_lock_and_reopen() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = CString::new(dir.path().join("enc.db").to_str().unwrap()).unwrap();
        let key = [7u8; 32];
        let open = |key: &[u8]| {
            let mut db: *mut TokuDb = std::ptr::null_mut();
            let status =
                unsafe { toku_open_encrypted(path.as_ptr(), key.as_ptr(), key.len(), &mut db) };
            (status, db)
        };

        let (status, db) = open(&key);
        assert!(matches!(status, TokuStatus::Ok));
        assert!(matches!(try_add_book(db, "Secret"), TokuStatus::Ok));
        unsafe { toku_close(db) };
        assert!(matches!(try_list_books(db).0, TokuStatus::ErrorClosed));

        let (status, _) = open(&[8u8; 32]);
        assert!(matches!(status, TokuStatus::ErrorDb));
        let (status, db) = open(&key);
        assert!(matches!(status, TokuStatus::Ok));
        assert_eq!(try_list_books(db).into_eq(), (TokuStatus::Ok as i32, 1));
        unsafe { toku_close(db) };
    }

    // ── Goodreads import with operation (#272) ─────────────────────────

    fn write_goodreads_csv(dir: &tempfile::TempDir) -> CString {
        let path = dir.path().join("goodreads.csv");
        std::fs::write(
            &path,
            "Book Id,Title,Author,My Rating,Exclusive Shelf,Bookshelves,Date Read\n\
             1,Dune,Frank Herbert,5,read,sci-fi,2024/03/15\n\
             2,Neuromancer,William Gibson,4,to-read,,2024/02/30\n\
             ,No Id,Nobody,0,to-read,,\n",
        )
        .unwrap();
        CString::new(path.to_str().unwrap()).unwrap()
    }

    fn import_with(
        db: *mut TokuDb,
        path: &CString,
        dry_run: bool,
        op: *const operation::TokuOperation,
    ) -> (TokuStatus, serde_json::Value) {
        let mut out: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_import_goodreads_op(db, path.as_ptr(), dry_run, op, &mut out) };
        let json = if out.is_null() {
            serde_json::Value::Null
        } else {
            let v = serde_json::from_str(unsafe { CStr::from_ptr(out) }.to_str().unwrap()).unwrap();
            unsafe { toku_free_string(out) };
            v
        };
        (status, json)
    }

    #[test]
    fn goodreads_preview_reports_details_and_commit_matches() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = write_goodreads_csv(&dir);
        let db = open_memory_db();
        let op = operation::toku_operation_new();

        let (status, preview) = import_with(db, &path, true, op);
        assert!(matches!(status, TokuStatus::Ok));
        assert_eq!(preview["dry_run"], true);
        assert_eq!(preview["imported"], 2);
        assert_eq!(preview["errors"], 1);
        assert!(
            preview["error_details"][0]
                .as_str()
                .unwrap()
                .contains("Book Id")
        );
        assert_eq!(
            preview["warnings"][0],
            "Date Read on 1 book couldn't be read"
        );
        assert_eq!(preview["imported_samples"][0]["title"], "Dune");
        assert_eq!(preview["status_counts"]["read"], 1);
        assert!(preview["import_id"].is_null());
        let (mut done, mut total) = (0usize, 0usize);
        unsafe { operation::toku_operation_progress(op, &mut done, &mut total) };
        assert_eq!((done, total), (3, 3));
        assert_eq!(try_list_books(db).into_eq(), (TokuStatus::Ok as i32, 0));

        let (status, real) = import_with(db, &path, false, std::ptr::null());
        assert!(matches!(status, TokuStatus::Ok));
        assert_eq!(real["imported"], preview["imported"]);
        assert!(real["import_id"].is_string());
        assert_eq!(try_list_books(db).into_eq(), (TokuStatus::Ok as i32, 2));

        let (_, again) = import_with(db, &path, false, std::ptr::null());
        assert_eq!(
            (again["imported"].clone(), again["skipped"].clone()),
            (0.into(), 2.into())
        );
        assert_eq!(try_list_books(db).into_eq(), (TokuStatus::Ok as i32, 2));

        unsafe { operation::toku_operation_free(op) };
        unsafe { toku_close(db) };
    }

    #[test]
    fn cancelled_goodreads_import_writes_nothing() {
        let dir = tempfile::TempDir::new().unwrap();
        let path = write_goodreads_csv(&dir);
        let db = open_memory_db();
        let op = operation::toku_operation_new();
        unsafe { operation::toku_operation_cancel(op) };

        let (status, json) = import_with(db, &path, false, op);
        assert!(matches!(status, TokuStatus::ErrorCancelled));
        assert!(json.is_null());
        assert_eq!(try_list_books(db).into_eq(), (TokuStatus::Ok as i32, 0));

        unsafe { operation::toku_operation_free(op) };
        unsafe { toku_close(db) };
    }

    /// `TokuStatus` has no `PartialEq` (it is a C enum); compare by discriminant.
    trait IntoEq {
        fn into_eq(self) -> (i32, usize);
    }
    impl IntoEq for (TokuStatus, usize) {
        fn into_eq(self) -> (i32, usize) {
            (self.0 as i32, self.1)
        }
    }
}
