//! Covers (R-06): the device-local cover cache, filled on add and on view.
//!
//! Like metadata lookups, the network call (`toku_cover_download`) takes no database handle;
//! the app reads what to do (`toku_cover_states`), downloads, then records the result
//! (`toku_cover_record`), each a short call on the handle. Cache files are `<sha256>.jpg|png`
//! in a directory the app chooses (its caches directory), and nothing about covers is synced:
//! another device fetches by the book's identifiers.

use std::ffi::c_char;
use std::panic::AssertUnwindSafe;
use std::path::Path;
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use toku_db::covers::{self, CoverResult, CoverState};
use toku_meta::{CoverKey, CoverOutcome, CoverSize, OpenLibrary, PauseScope, ProviderBackoff};

use crate::metadata::{db_status, meta_status, open_library, run};
use crate::operation::TokuOperation;
use crate::{
    Database, TokuDb, TokuStatus, clear_last_error, cstr_to_str, ffi_guard, lock, lookup,
    set_last_error, write_json,
};

/// Most books in one `toku_cover_states` call.
const MAX_STATE_BATCH: usize = 200;
/// Unreferenced cache files younger than this are kept (an add may be about to use them).
const PRUNE_AGE: Duration = Duration::from_secs(24 * 60 * 60);

macro_rules! out_check {
    ($($ptr:expr),+) => {
        $(if $ptr.is_null() {
            set_last_error("null output pointer");
            return TokuStatus::ErrorNullPointer;
        })+
    };
}

macro_rules! str_arg {
    ($ptr:expr) => {
        match unsafe { cstr_to_str($ptr) } {
            Ok(s) => s,
            Err(status) => return status,
        }
    };
}

/// Where to save Open Library throttling pauses so relaunching doesn't bypass them. Call once
/// at launch, before any cover or metadata request (a file outside the cover cache and the
/// library).
///
/// # Safety
/// `state_path` must be a valid NUL-terminated UTF-8 path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_cover_configure(state_path: *const c_char) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let path = str_arg!(state_path);
        ProviderBackoff::global().configure(Path::new(path));
        TokuStatus::Ok
    }))
}

#[derive(Serialize)]
struct StateEntry {
    book_id: String,
    #[serde(flatten)]
    state: CoverState,
}

/// What to do for each book's cover. `book_ids_json` is a JSON array of book IDs (at most 200);
/// writes `[{"book_id", "state": "cached"|"none"|"wait"|"fetch"|"unavailable", …}]`:
/// `cached` has `file_name` (in the cover cache; if missing, fetch `source`), `wait` has
/// `retry_at`, `fetch` has `key`. Never uses the network.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `book_ids_json` must be a valid NUL-terminated UTF-8 string.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_cover_states(
    db: *mut TokuDb,
    book_ids_json: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        out_check!(out_json);
        let json = str_arg!(book_ids_json);
        let ids: Vec<String> = match serde_json::from_str(json) {
            Ok(ids) => ids,
            Err(e) => {
                set_last_error(&format!("expected a JSON array of book IDs: {e}"));
                return TokuStatus::ErrorInvalidArgument;
            }
        };
        if ids.len() > MAX_STATE_BATCH {
            set_last_error(&format!("at most {MAX_STATE_BATCH} books per call"));
            return TokuStatus::ErrorInvalidArgument;
        }
        acquire_db!(db => handle);
        let mut entries = Vec::with_capacity(ids.len());
        for id in ids {
            let state = match uuid::Uuid::parse_str(&id) {
                Ok(uuid) => match covers::cover_state(handle, &uuid) {
                    Ok(state) => state,
                    Err(e) => return db_status(e, "failed to read covers"),
                },
                Err(_) => CoverState::Unavailable,
            };
            entries.push(StateEntry { book_id: id, state });
        }
        write_json(&entries, out_json)
    }))
}

#[derive(Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum DownloadOutcome {
    Saved {
        hash: String,
        file_name: String,
    },
    None,
    Throttled {
        scope: PauseScope,
        until: DateTime<Utc>,
    },
}

impl From<CoverOutcome> for DownloadOutcome {
    fn from(outcome: CoverOutcome) -> Self {
        match outcome {
            CoverOutcome::Saved { hash, file_name } => DownloadOutcome::Saved { hash, file_name },
            CoverOutcome::NoCover => DownloadOutcome::None,
            CoverOutcome::Throttled { scope, until } => DownloadOutcome::Throttled { scope, until },
        }
    }
}

fn download_with(
    ol: &OpenLibrary,
    key: &str,
    covers_dir: &str,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    let key: CoverKey = match key.parse() {
        Ok(key) => key,
        Err(e) => return meta_status(e),
    };
    let dir = Path::new(covers_dir);
    match run(op, || ol.download_cover(&key, CoverSize::Medium, dir)) {
        Ok(outcome) => write_json(&DownloadOutcome::from(outcome), out_json),
        Err(status) => status,
    }
}

/// Download the cover for `key` (`id:<n>`, `olid:OL<n>M`, or `isbn:<isbn>`) into `covers_dir`.
/// Writes `{"outcome": "saved", "hash", "file_name"}`, `{"outcome": "none"}` (Open Library has
/// no cover), or `{"outcome": "throttled", "scope": "isbn"|"all", "until"}` (nothing requested;
/// retry after `until`). Errors as `toku_meta_lookup_isbn` (offline → `ERROR_NETWORK`;
/// `ERROR_PROVIDER` also for an unusable image). Blocks; keep `op` alive until it returns.
///
/// # Safety
/// - `key` and `covers_dir` must be valid NUL-terminated UTF-8 strings.
/// - `op` must be null or a live operation from `toku_operation_new`.
/// - `out_json` must be a valid pointer to a `*mut c_char`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_cover_download(
    key: *const c_char,
    covers_dir: *const c_char,
    op: *const TokuOperation,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        out_check!(out_json);
        let key = str_arg!(key);
        let dir = str_arg!(covers_dir);
        match open_library() {
            Ok(ol) => download_with(ol, key, dir, op, out_json),
            Err(e) => e.into_status(),
        }
    }))
}

#[derive(Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
enum RecordInput {
    Saved { hash: String, file_name: String },
    None,
    Throttled { until: DateTime<Utc> },
    Failed { retry_at: DateTime<Utc> },
}

/// Record a download for `book_id` by `key`: `result_json` is a `toku_cover_download` outcome,
/// or `{"outcome": "failed", "retry_at"}` (a server error or an image the app couldn't decode).
/// Don't record being offline or cancelled. Writes whether it was recorded to `*out_recorded`
/// (false when the book was deleted or its identifiers changed meanwhile).
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `book_id`, `key`, and `result_json` must be valid NUL-terminated UTF-8 strings.
/// - `out_recorded` must be a valid pointer to a `bool`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_cover_record(
    db: *mut TokuDb,
    book_id: *const c_char,
    key: *const c_char,
    result_json: *const c_char,
    out_recorded: *mut bool,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        out_check!(out_recorded);
        let book_id = match uuid::Uuid::parse_str(str_arg!(book_id)) {
            Ok(id) => id,
            Err(_) => {
                set_last_error("invalid book ID");
                return TokuStatus::ErrorInvalidArgument;
            }
        };
        let key = str_arg!(key);
        let result = match serde_json::from_str::<RecordInput>(str_arg!(result_json)) {
            Ok(RecordInput::Saved { hash, file_name }) => CoverResult::Saved { hash, file_name },
            Ok(RecordInput::None) => CoverResult::NoCover,
            Ok(RecordInput::Throttled { until }) => CoverResult::Failed { retry_at: until },
            Ok(RecordInput::Failed { retry_at }) => CoverResult::Failed { retry_at },
            Err(e) => {
                set_last_error(&format!("invalid cover result: {e}"));
                return TokuStatus::ErrorInvalidArgument;
            }
        };
        acquire_db!(db => handle);
        match covers::record_cover(handle, &book_id, key, &result) {
            Ok(recorded) => {
                unsafe { *out_recorded = recorded };
                TokuStatus::Ok
            }
            Err(e) => db_status(e, "failed to record the cover"),
        }
    }))
}

/// Delete cover-cache files in `covers_dir` that no book refers to and that are older than a
/// day (and leftover temporary files). Writes the number removed to `*out_removed`. Only files
/// the cache itself writes are touched.
///
/// # Safety
/// - `db` must be a valid handle from `toku_open`.
/// - `covers_dir` must be a valid NUL-terminated UTF-8 string.
/// - `out_removed` must be a valid pointer to a `u32`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_cover_prune(
    db: *mut TokuDb,
    covers_dir: *const c_char,
    out_removed: *mut u32,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        out_check!(out_removed);
        let dir = Path::new(str_arg!(covers_dir));
        let referenced = {
            acquire_db!(db => handle);
            match covers::referenced_cover_files(handle) {
                Ok(names) => names,
                Err(e) => return db_status(e, "failed to read covers"),
            }
        };
        unsafe { *out_removed = prune(dir, &referenced, SystemTime::now()) };
        TokuStatus::Ok
    }))
}

fn prune(dir: &Path, referenced: &std::collections::HashSet<String>, now: SystemTime) -> u32 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = covers::is_cache_file_name(&name) || covers::is_cache_temp_name(&name);
        if !ours || referenced.contains(&name) {
            continue;
        }
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| now.duration_since(m).ok())
            .is_some_and(|age| age >= PRUNE_AGE);
        if old
            && entry.file_type().is_ok_and(|t| t.is_file())
            && std::fs::remove_file(entry.path()).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{register, toku_free_string};
    use std::collections::{HashMap, HashSet};
    use std::ffi::{CStr, CString};
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use toku_db::{NewBook, add_book_full};
    use toku_meta::Pacer;

    fn jpeg() -> Vec<u8> {
        vec![
            0xFF, 0xD8, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0, 20, 0, 10, 3, 1, 0x22, 0, 2, 0x11, 1, 3,
            0x11, 1, 0xFF, 0xD9,
        ]
    }

    fn serve(routes: HashMap<&'static str, (u16, Vec<u8>)>) -> OpenLibrary {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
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
                let (status, body) = routes.get(path).cloned().unwrap_or((404, vec![]));
                let _ = stream.write_all(
                    format!(
                        "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    )
                    .as_bytes(),
                );
                let _ = stream.write_all(&body);
            }
        });
        OpenLibrary::with_base_url(&base, Arc::new(Pacer::new(Duration::ZERO))).unwrap()
    }

    fn take(out: *mut c_char) -> serde_json::Value {
        let json = unsafe { CStr::from_ptr(out) }.to_str().unwrap().to_string();
        unsafe { toku_free_string(out) };
        serde_json::from_str(&json).unwrap()
    }

    fn states(db: *mut TokuDb, ids: &[&str]) -> serde_json::Value {
        let json = CString::new(serde_json::to_string(ids).unwrap()).unwrap();
        let mut out = std::ptr::null_mut();
        let status = unsafe { toku_cover_states(db, json.as_ptr(), &mut out) };
        assert!(matches!(status, TokuStatus::Ok));
        take(out)
    }

    fn record(
        db: *mut TokuDb,
        id: &str,
        key: &str,
        result: &serde_json::Value,
    ) -> (TokuStatus, bool) {
        let (id, key, result) = (
            CString::new(id).unwrap(),
            CString::new(key).unwrap(),
            CString::new(result.to_string()).unwrap(),
        );
        let mut recorded = false;
        let status = unsafe {
            toku_cover_record(
                db,
                id.as_ptr(),
                key.as_ptr(),
                result.as_ptr(),
                &mut recorded,
            )
        };
        (status, recorded)
    }

    #[test]
    fn state_download_record_then_cached() {
        let database = Database::open_in_memory().unwrap();
        let id = add_book_full(
            &database,
            &NewBook {
                title: "Dune".into(),
                isbns: vec!["9780441172719".into()],
                cover_id: Some(8231856),
                ..NewBook::default()
            },
        )
        .unwrap()
        .book_id
        .to_string();
        let db = register(database);
        let s = states(db, &[&id, "not-a-uuid"]);
        assert_eq!(s[0]["state"], "fetch");
        assert_eq!(s[0]["key"], "id:8231856");
        assert_eq!(s[1]["state"], "unavailable");

        let ol = serve(HashMap::from([("/b/id/8231856-M.jpg", (200, jpeg()))]));
        let dir = tempfile::tempdir().unwrap();
        let mut out = std::ptr::null_mut();
        let status = download_with(
            &ol,
            "id:8231856",
            dir.path().to_str().unwrap(),
            std::ptr::null(),
            &mut out,
        );
        assert!(matches!(status, TokuStatus::Ok));
        let outcome = take(out);
        assert_eq!(outcome["outcome"], "saved");
        let file = outcome["file_name"].as_str().unwrap().to_string();
        assert!(dir.path().join(&file).exists());

        assert!(matches!(
            record(db, &id, "id:8231856", &outcome),
            (TokuStatus::Ok, true)
        ));
        let s = states(db, &[&id]);
        assert_eq!(s[0]["state"], "cached");
        assert_eq!(s[0]["file_name"], file.as_str());

        // A key that isn't the book's is ignored, not an error.
        assert!(matches!(
            record(db, &id, "olid:OL1M", &outcome),
            (TokuStatus::Ok, false)
        ));
        unsafe { crate::toku_close(db) };
    }

    #[test]
    fn no_cover_moves_on_and_bad_input_is_rejected() {
        let database = Database::open_in_memory().unwrap();
        let id = add_book_full(
            &database,
            &NewBook {
                title: "Dune".into(),
                isbns: vec!["9780441172719".into()],
                cover_id: Some(5),
                ..NewBook::default()
            },
        )
        .unwrap()
        .book_id
        .to_string();
        let db = register(database);
        let ol = serve(HashMap::new());
        let dir = tempfile::tempdir().unwrap();
        let mut out = std::ptr::null_mut();
        download_with(
            &ol,
            "id:5",
            dir.path().to_str().unwrap(),
            std::ptr::null(),
            &mut out,
        );
        let outcome = take(out);
        assert_eq!(outcome, serde_json::json!({"outcome": "none"}));
        record(db, &id, "id:5", &outcome);
        assert_eq!(states(db, &[&id])[0]["key"], "isbn:9780441172719");

        let mut out = std::ptr::null_mut();
        let status = download_with(&ol, "url:http://x", "/tmp", std::ptr::null(), &mut out);
        assert!(matches!(status, TokuStatus::ErrorInvalidArgument));
        let unsafe_name =
            serde_json::json!({"outcome": "saved", "hash": "x", "file_name": "../x.jpg"});
        assert!(matches!(
            record(db, &id, "isbn:9780441172719", &unsafe_name).0,
            TokuStatus::ErrorInvalidArgument
        ));
        assert!(matches!(
            record(
                db,
                &id,
                "isbn:9780441172719",
                &serde_json::json!({"outcome": "?"})
            )
            .0,
            TokuStatus::ErrorInvalidArgument
        ));
        unsafe { crate::toku_close(db) };
    }

    #[test]
    fn offline_is_a_network_error() {
        let closed = TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", closed.local_addr().unwrap());
        drop(closed);
        let ol = OpenLibrary::with_base_url(&base, Arc::new(Pacer::new(Duration::ZERO))).unwrap();
        let mut out = std::ptr::null_mut();
        let status = download_with(&ol, "id:1", "/tmp", std::ptr::null(), &mut out);
        assert!(matches!(status, TokuStatus::ErrorNetwork));
    }

    #[test]
    fn prune_removes_only_old_unreferenced_cache_files() {
        let dir = tempfile::tempdir().unwrap();
        let name = |c: char| format!("{}.jpg", c.to_string().repeat(64));
        let old = SystemTime::now() - Duration::from_secs(2 * 24 * 60 * 60);
        for file in [
            name('a'),
            name('b'),
            name('c'),
            format!(".{}.1.2.tmp", "d".repeat(64)),
            ".other.tmp".to_string(),
            "notes.txt".to_string(),
        ] {
            let path = dir.path().join(&file);
            std::fs::write(&path, b"x").unwrap();
            if file != name('c') {
                std::fs::File::options()
                    .write(true)
                    .open(&path)
                    .unwrap()
                    .set_modified(old)
                    .unwrap();
            }
        }
        let referenced: HashSet<String> = [name('a')].into();
        assert_eq!(prune(dir.path(), &referenced, SystemTime::now()), 2);
        let mut left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec![
                ".other.tmp".to_string(),
                name('a'),
                name('c'),
                "notes.txt".to_string()
            ]
        );
    }
}
