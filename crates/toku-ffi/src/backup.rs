//! Backup, restore, and open-format export for the apps (R-12).
//!
//! - **Backup**: [`toku_backup_key_new`] derives a key from a passphrase (Argon2id, slow; no
//!   database handle needed), then [`toku_backup_write`] seals the library into a backup file
//!   (holding the handle only for the export). Backups made here are always encrypted.
//! - **Restore**: [`toku_backup_inspect`] reads what a file is; [`toku_backup_key_for`] derives
//!   its key from the passphrase; [`toku_restore_stage`] decrypts it into a new database beside
//!   the library and verifies it, without touching the library. With the library closed,
//!   [`toku_restore_install`] swaps it in; after the restored library opened,
//!   [`toku_restore_commit`] finishes (or [`toku_restore_rollback`] undoes it);
//!   [`toku_restore_discard`] drops a staged restore that won't be installed. At launch,
//!   [`toku_restore_recover`] finishes or undoes an interrupted restore. A restore turns sync
//!   off (see `toku_export::restore`).
//! - **Export**: [`toku_export_library`] writes JSON or CSV.
//!
//! Only `toku_backup_write` and `toku_export_library` take a database handle.

use std::ffi::c_char;
use std::panic::AssertUnwindSafe;
use std::path::Path;

use serde::Serialize;
use toku_core::backup_schema::{BackupCounts, BackupKdf};
use toku_core::crypto::SyncKey;
use toku_export::ExportError;
use toku_export::restore;

use crate::{
    TokuDb, TokuStatus, clear_last_error, cstr_to_str, ffi_guard, lock, lookup, set_last_error,
    write_json,
};

/// A backup key derived from a passphrase. Create with `toku_backup_key_new` or
/// `toku_backup_key_for`; free with `toku_backup_key_free`. Any thread may use it.
pub struct TokuBackupKey {
    key: SyncKey,
    kdf: BackupKdf,
}

/// What a backup file is, before it is decrypted.
#[derive(Serialize)]
struct Inspection {
    format_version: u32,
    created_at: String,
    /// `none`, `passphrase`, or `sync_key` (made by the toku command-line tool with sync on;
    /// not restorable in the apps).
    encryption: &'static str,
    /// As stated by the file (verified when the backup is staged).
    counts: BackupCounts,
}

/// Map a backup error to a status with a user-facing message.
fn export_status(error: ExportError, context: &str) -> TokuStatus {
    let (status, message) = match error {
        ExportError::Crypto(_) => (
            TokuStatus::ErrorWrongKey,
            "The backup couldn't be decrypted: the passphrase is wrong, or the file was changed \
             or damaged."
                .to_string(),
        ),
        ExportError::Inconsistent(_) => (
            TokuStatus::ErrorInvalidArgument,
            "This backup was changed or damaged, so it can't be restored.".to_string(),
        ),
        ExportError::Malformed(_) | ExportError::Zip(_) => (
            TokuStatus::ErrorInvalidArgument,
            "This file isn't a toku backup, or it's damaged.".to_string(),
        ),
        ExportError::UnsupportedVersion(..) => (
            TokuStatus::ErrorInvalidArgument,
            "This backup is in an early toku format that can't be restored.".to_string(),
        ),
        ExportError::FutureVersion(..) => (
            TokuStatus::ErrorInvalidArgument,
            "This backup was made by a newer version of toku. Update toku to restore it."
                .to_string(),
        ),
        e => (TokuStatus::ErrorDb, format!("{context}: {e}")),
    };
    set_last_error(&message);
    status
}

/// Read a required path argument.
///
/// # Safety
/// `ptr` must be null or a valid NUL-terminated string.
unsafe fn path_arg<'a>(ptr: *const c_char) -> Result<&'a Path, TokuStatus> {
    unsafe { cstr_to_str(ptr) }.map(Path::new)
}

/// Derive a new backup key from `passphrase` with a fresh random salt (Argon2id; takes about a
/// second and 64 MB of memory). Writes the key to `*out_key`; free it with
/// `toku_backup_key_free`.
///
/// # Safety
/// `passphrase` must be a valid NUL-terminated string; `out_key` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_backup_key_new(
    passphrase: *const c_char,
    out_key: *mut *mut TokuBackupKey,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_key.is_null() {
            set_last_error("null out_key pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let passphrase = match unsafe { cstr_to_str(passphrase) } {
            Ok(p) => p,
            Err(st) => return st,
        };
        if passphrase.is_empty() {
            set_last_error("A backup needs a passphrase.");
            return TokuStatus::ErrorInvalidArgument;
        }
        let derived = BackupKdf::generate().and_then(|kdf| {
            let key = kdf.derive_key(passphrase)?;
            Ok(TokuBackupKey { key, kdf })
        });
        match derived {
            Ok(key) => {
                unsafe { *out_key = Box::into_raw(Box::new(key)) };
                TokuStatus::Ok
            }
            Err(e) => {
                set_last_error(&format!("couldn't derive the backup key: {e}"));
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Derive the key of the passphrase-encrypted backup at `backup_path` from `passphrase` (with
/// the salt stored in the backup). A wrong passphrase isn't detected here but when staging.
///
/// # Safety
/// String arguments must be valid NUL-terminated strings; `out_key` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_backup_key_for(
    backup_path: *const c_char,
    passphrase: *const c_char,
    out_key: *mut *mut TokuBackupKey,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_key.is_null() {
            set_last_error("null out_key pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let (path, passphrase) = match unsafe {
            path_arg(backup_path).and_then(|p| Ok((p, cstr_to_str(passphrase)?)))
        } {
            Ok(args) => args,
            Err(st) => return st,
        };
        let manifest = match toku_export::read_backup_manifest(path) {
            Ok(m) => m,
            Err(e) => return export_status(e, "couldn't read the backup"),
        };
        let Some(kdf) = manifest.kdf.filter(|_| manifest.encrypted) else {
            set_last_error(if manifest.encrypted {
                "This backup was encrypted with a sync key, so it can only be restored with \
                 the toku command-line tool."
            } else {
                "This backup isn't encrypted; it needs no passphrase."
            });
            return TokuStatus::ErrorInvalidArgument;
        };
        match kdf.derive_key(passphrase) {
            Ok(key) => {
                unsafe { *out_key = Box::into_raw(Box::new(TokuBackupKey { key, kdf })) };
                TokuStatus::Ok
            }
            Err(e) => {
                set_last_error(&format!("This backup can't be opened by this version: {e}"));
                TokuStatus::ErrorInvalidArgument
            }
        }
    }))
}

/// Free a backup key (null is ignored).
///
/// # Safety
/// `key` must be null or come from `toku_backup_key_new` / `toku_backup_key_for`, and not be
/// used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_backup_key_free(key: *mut TokuBackupKey) {
    if !key.is_null() {
        let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
            drop(unsafe { Box::from_raw(key) });
        }));
    }
}

/// Describe the backup at `backup_path` without decrypting it: `{format_version, created_at,
/// encryption, counts}` as JSON in `*out_json` (free with `toku_free_string`). Unsupported
/// versions and files that aren't backups fail with a user-facing message.
///
/// # Safety
/// `backup_path` must be a valid NUL-terminated string; `out_json` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_backup_inspect(
    backup_path: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let path = match unsafe { path_arg(backup_path) } {
            Ok(p) => p,
            Err(st) => return st,
        };
        match toku_export::read_backup_manifest(path) {
            Ok(m) => write_json(
                &Inspection {
                    format_version: m.format_version,
                    encryption: match (m.encrypted, m.kdf.is_some()) {
                        (false, _) => "none",
                        (true, true) => "passphrase",
                        (true, false) => "sync_key",
                    },
                    created_at: m.created_at,
                    counts: m.counts,
                },
                out_json,
            ),
            Err(e) => export_status(e, "couldn't read the backup"),
        }
    }))
}

/// Write an encrypted backup of the library to `output_path` (replacing it), sealed with `key`.
/// A summary `{counts, encrypted, files_omitted}` goes to `*out_json` (free with
/// `toku_free_string`). Holds the handle only while the library is read and written out.
///
/// # Safety
/// `db` must be a handle from `toku_open`; `key` a live key; strings valid NUL-terminated
/// strings; `out_json` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_backup_write(
    db: *mut TokuDb,
    key: *const TokuBackupKey,
    output_path: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if key.is_null() || out_json.is_null() {
            set_last_error("null key or out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let key = unsafe { &*key };
        let output = match unsafe { path_arg(output_path) } {
            Ok(p) => p,
            Err(st) => return st,
        };
        let shared = match lookup(db) {
            Ok(shared) => shared,
            Err(status) => return status,
        };
        let guard = lock(&shared);
        let Some(handle) = guard.as_ref() else {
            set_last_error("database handle is closed or invalid");
            return TokuStatus::ErrorClosed;
        };
        // A sealed backup reads no binaries, so no data directory is needed.
        match toku_export::export_backup_with_kdf(
            handle,
            Path::new(""),
            output,
            &key.key,
            key.kdf.clone(),
        ) {
            Ok(summary) => write_json(&summary, out_json),
            Err(e) => {
                let _ = std::fs::remove_file(output);
                export_status(e, "couldn't write the backup")
            }
        }
    }))
}

/// Decrypt the backup at `backup_path` with `key` (null for an unencrypted backup) into a new
/// database beside `library_path`, and verify it. The library is not touched. Writes
/// `{staged_path, created_at, encrypted, counts}` to `*out_json` (free with
/// `toku_free_string`). A wrong passphrase fails with `TOKU_STATUS_ERROR_WRONG_KEY`.
///
/// # Safety
/// Strings must be valid NUL-terminated strings; `key` null or a live key; `out_json` valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_restore_stage(
    backup_path: *const c_char,
    key: *const TokuBackupKey,
    library_path: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let (backup, library) =
            match unsafe { path_arg(backup_path).and_then(|b| Ok((b, path_arg(library_path)?))) } {
                Ok(args) => args,
                Err(st) => return st,
            };
        let key = (!key.is_null()).then(|| unsafe { &(*key).key });
        match restore::stage_restore(backup, key, library) {
            Ok(staged) => write_json(&staged, out_json),
            Err(e) => export_status(e, "couldn't restore the backup"),
        }
    }))
}

/// Run `f` on a library path argument and map its error.
fn on_library(
    library_path: *const c_char,
    context: &str,
    f: impl FnOnce(&Path) -> Result<(), ExportError>,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let path = match unsafe { path_arg(library_path) } {
            Ok(p) => p,
            Err(st) => return st,
        };
        match f(path) {
            Ok(()) => TokuStatus::Ok,
            Err(e) => export_status(e, context),
        }
    }))
}

/// Put the staged library in place of `library_path`, which must be closed. On failure,
/// everything is put back. Then open the library and call `toku_restore_commit` (or
/// `toku_restore_rollback` if it doesn't open).
///
/// # Safety
/// `library_path` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_restore_install(library_path: *const c_char) -> TokuStatus {
    on_library(library_path, "couldn't replace the library", |p| {
        restore::install_restore(p)
    })
}

/// Finish an installed restore: delete the previous library and sync credentials.
///
/// # Safety
/// `library_path` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_restore_commit(library_path: *const c_char) -> TokuStatus {
    on_library(library_path, "couldn't finish the restore", |p| {
        restore::commit_restore(p)
    })
}

/// Delete a staged restore that won't be installed.
///
/// # Safety
/// `library_path` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_restore_discard(library_path: *const c_char) -> TokuStatus {
    on_library(library_path, "couldn't discard the staged restore", |p| {
        restore::discard_restore(p)
    })
}

/// Undo an installed or interrupted restore; the library must be closed.
///
/// # Safety
/// `library_path` must be a valid NUL-terminated string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_restore_rollback(library_path: *const c_char) -> TokuStatus {
    on_library(library_path, "couldn't undo the restore", |p| {
        restore::rollback_restore(p)
    })
}

/// At launch, before opening the library: finish or undo an interrupted restore. Writes
/// `"none"`, `"rolled_back"`, or `"installed"` (JSON) to `*out_json` (free with
/// `toku_free_string`). For `installed`, open the library, then call `toku_restore_commit`.
///
/// # Safety
/// `library_path` must be a valid NUL-terminated string; `out_json` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_restore_recover(
    library_path: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let path = match unsafe { path_arg(library_path) } {
            Ok(p) => p,
            Err(st) => return st,
        };
        match restore::recover_restore(path) {
            Ok(outcome) => write_json(&outcome, out_json),
            Err(e) => export_status(e, "couldn't recover an interrupted restore"),
        }
    }))
}

/// Export the library to `output_path` (replacing it) as `format`: `json` or `csv`.
///
/// # Safety
/// `db` must be a handle from `toku_open`; strings valid NUL-terminated strings.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_export_library(
    db: *mut TokuDb,
    format: *const c_char,
    output_path: *const c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        let (format, output) =
            match unsafe { cstr_to_str(format).and_then(|f| Ok((f, path_arg(output_path)?))) } {
                Ok(args) => args,
                Err(st) => return st,
            };
        if format != "json" && format != "csv" {
            set_last_error(&format!("unknown export format: {format}"));
            return TokuStatus::ErrorInvalidArgument;
        }
        let shared = match lookup(db) {
            Ok(shared) => shared,
            Err(status) => return status,
        };
        let guard = lock(&shared);
        let Some(handle) = guard.as_ref() else {
            set_last_error("database handle is closed or invalid");
            return TokuStatus::ErrorClosed;
        };
        let written = std::fs::File::create(output)
            .map_err(ExportError::from)
            .and_then(|file| {
                let mut writer = std::io::BufWriter::new(file);
                if format == "json" {
                    toku_export::export_json(handle, &mut writer)?;
                } else {
                    toku_export::export_csv(handle, &mut writer)?;
                }
                std::io::Write::flush(&mut writer)?;
                Ok(())
            });
        match written {
            Ok(()) => TokuStatus::Ok,
            Err(e) => {
                let _ = std::fs::remove_file(output);
                export_status(e, "couldn't export the library")
            }
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{toku_close, toku_free_string, toku_open};
    use std::ffi::{CStr, CString};

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    fn c_path(p: &Path) -> CString {
        c(p.to_str().unwrap())
    }

    fn take(json: *mut c_char) -> serde_json::Value {
        let value =
            serde_json::from_str(unsafe { CStr::from_ptr(json) }.to_str().unwrap()).unwrap();
        unsafe { toku_free_string(json) };
        value
    }

    fn open(path: &Path) -> *mut TokuDb {
        let mut db = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_open(c_path(path).as_ptr(), &mut db) },
            TokuStatus::Ok
        ));
        db
    }

    fn books(path: &Path) -> usize {
        let db = toku_db::Database::open_existing(path).unwrap();
        toku_db::BookRepository::new(&db)
            .list_books()
            .unwrap()
            .len()
    }

    #[test]
    fn backup_then_restore_through_the_c_api() {
        let tmp = tempfile::TempDir::new().unwrap();
        let library = tmp.path().join("library.db");
        let today = chrono::NaiveDate::from_ymd_opt(2026, 4, 15).unwrap();
        toku_db::fixtures::create_demo_library(&library, today).unwrap();
        let total = books(&library);
        let backup = tmp.path().join("library.tokubackup");

        // Back up with a passphrase.
        let mut key = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_backup_key_new(c("secret words").as_ptr(), &mut key) },
            TokuStatus::Ok
        ));
        let db = open(&library);
        let mut json = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_backup_write(db, key, c_path(&backup).as_ptr(), &mut json) },
            TokuStatus::Ok
        ));
        let summary = take(json);
        assert_eq!(summary["encrypted"], true);
        // Counts include deleted books (kept as tombstones); `total` is live books.
        let rows = summary["counts"]["books"].clone();
        assert!(rows.as_u64().unwrap() as usize >= total);
        unsafe { toku_backup_key_free(key) };

        // Exports.
        for format in ["json", "csv"] {
            let out = tmp.path().join(format!("library.{format}"));
            assert!(matches!(
                unsafe { toku_export_library(db, c(format).as_ptr(), c_path(&out).as_ptr()) },
                TokuStatus::Ok
            ));
            assert!(std::fs::read_to_string(&out).unwrap().contains("Dune"));
        }

        // Change the library (closed first).
        unsafe { toku_close(db) };
        {
            let db = toku_db::Database::open_existing(&library).unwrap();
            db.conn
                .execute("DELETE FROM books WHERE title = 'Dune'", [])
                .unwrap();
        }
        assert_eq!(books(&library), total - 1);

        // Inspect, then a wrong passphrase stages nothing.
        let mut json = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_backup_inspect(c_path(&backup).as_ptr(), &mut json) },
            TokuStatus::Ok
        ));
        assert_eq!(take(json)["encryption"], "passphrase");
        let stage = |passphrase: &str| {
            let mut key = std::ptr::null_mut();
            assert!(matches!(
                unsafe {
                    toku_backup_key_for(c_path(&backup).as_ptr(), c(passphrase).as_ptr(), &mut key)
                },
                TokuStatus::Ok
            ));
            let mut json = std::ptr::null_mut();
            let status = unsafe {
                toku_restore_stage(
                    c_path(&backup).as_ptr(),
                    key,
                    c_path(&library).as_ptr(),
                    &mut json,
                )
            };
            unsafe { toku_backup_key_free(key) };
            (status, json)
        };
        assert!(matches!(stage("wrong words").0, TokuStatus::ErrorWrongKey));
        assert!(!restore::staged_path(&library).exists());

        let (status, json) = stage("secret words");
        assert!(matches!(status, TokuStatus::Ok));
        assert_eq!(take(json)["counts"]["books"], rows);
        let lib = c_path(&library);
        assert!(matches!(
            unsafe { toku_restore_install(lib.as_ptr()) },
            TokuStatus::Ok
        ));
        let mut json = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_restore_recover(lib.as_ptr(), &mut json) },
            TokuStatus::Ok
        ));
        assert_eq!(take(json), "installed");
        let db = open(&library);
        unsafe { toku_close(db) };
        assert!(matches!(
            unsafe { toku_restore_commit(lib.as_ptr()) },
            TokuStatus::Ok
        ));
        assert_eq!(books(&library), total);
    }

    #[test]
    fn a_file_that_isnt_a_backup_is_reported() {
        let tmp = tempfile::TempDir::new().unwrap();
        let path = tmp.path().join("notes.txt");
        std::fs::write(&path, "hello").unwrap();
        let mut json = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_backup_inspect(c_path(&path).as_ptr(), &mut json) },
            TokuStatus::ErrorInvalidArgument
        ));
        let message = unsafe { CStr::from_ptr(crate::toku_last_error()) };
        assert!(message.to_str().unwrap().contains("isn't a toku backup"));
    }
}
