//! Sync enrollment over the C ABI (#273; `specs/002-sync-key-enrollment/contracts/enrollment-ffi.md`).
//!
//! - **Key handle**: [`TokuSyncKey`] keeps a sync key in Rust memory (zeroized on free). Raw
//!   bytes leave only through [`toku_sync_key_export`], to write the Keychain item.
//! - **State machine**: [`toku_enrollment_state`] reports where the library is;
//!   [`toku_enrollment_apply`] applies one event in one transaction and returns the actions the
//!   app must perform next. The key the core holds for a database handle (a new library's key,
//!   or an adopted one) is kept here, never persisted, and dropped when the handle closes.
//!
//! No JSON output or `toku_last_error` message contains key material.

use std::collections::HashMap;
use std::ffi::c_char;
use std::panic::AssertUnwindSafe;
use std::sync::{Mutex, OnceLock};

use chrono::Utc;
use serde::Serialize;
use toku_core::SyncKey;
use toku_core::crypto::recovery_kit::{self, KitError};
use toku_core::crypto::{KeyCheck, verify_sync_key_check};
use toku_core::sync_enrollment::{
    Action, Enrollment, Event, KeyChange, Reason, State, UserAction, describe,
};
use toku_db::{Database, apply_enrollment_event, load_enrollment};
use uuid::Uuid;

use crate::metadata::db_status;
use crate::{
    TokuDb, TokuStatus, clear_last_error, cstr_to_str, ffi_guard, lock, lookup, set_last_error,
    write_json,
};

/// A sync key held in Rust memory. Create with `toku_sync_key_generate`,
/// `toku_sync_key_from_bytes`, `toku_recovery_kit_decode`, or `toku_enrollment_key`; free with
/// `toku_sync_key_free`. Any thread may use it.
pub struct TokuSyncKey {
    pub(crate) key: SyncKey,
}

impl TokuSyncKey {
    pub(crate) fn boxed(key: SyncKey) -> *mut TokuSyncKey {
        Box::into_raw(Box::new(TokuSyncKey { key }))
    }
}

/// A copy of a key (keys aren't `Clone` on purpose).
pub(crate) fn copy_key(key: &SyncKey) -> SyncKey {
    // 32 bytes in, 32 bytes out: from_exported_bytes can't fail here.
    SyncKey::from_exported_bytes(key.as_exported_bytes()).unwrap_or_else(|_| unreachable!())
}

/// The key the core holds for each database handle (by handle token).
fn held_keys() -> &'static Mutex<HashMap<usize, SyncKey>> {
    static KEYS: OnceLock<Mutex<HashMap<usize, SyncKey>>> = OnceLock::new();
    KEYS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Forget the key held for a database handle (on close).
pub(crate) fn forget_held_key(db: *mut TokuDb) {
    lock(held_keys()).remove(&(db as usize));
}

pub(crate) fn held_key_copy(db: *mut TokuDb) -> Option<SyncKey> {
    lock(held_keys()).get(&(db as usize)).map(copy_key)
}

/// `toku_enrollment_state` and `toku_enrollment_apply` output.
#[derive(Serialize)]
struct EnrollmentJson {
    state: State,
    #[serde(skip_serializing_if = "Option::is_none")]
    library_id: Option<Uuid>,
    reason: Reason,
    user_actions: Vec<UserAction>,
    #[serde(skip_serializing_if = "Option::is_none")]
    actions: Option<Vec<Action>>,
}

fn state_json(enrollment: &Enrollment) -> EnrollmentJson {
    let (reason, user_actions) = describe(enrollment);
    EnrollmentJson {
        state: enrollment.state,
        library_id: enrollment.library_id,
        reason,
        user_actions,
        actions: None,
    }
}

/// Generate a new random sync key. Free it with `toku_sync_key_free`.
///
/// # Safety
/// `out` must be a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_key_generate(out: *mut *mut TokuSyncKey) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out.is_null() {
            set_last_error("out pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        match SyncKey::generate() {
            Ok(key) => {
                unsafe { *out = TokuSyncKey::boxed(key) };
                TokuStatus::Ok
            }
            Err(_) => {
                set_last_error("couldn't generate a sync key: the system random source failed");
                TokuStatus::ErrorDb
            }
        }
    }))
}

/// Make a key handle from the 32 bytes read from the Keychain item. Free it with
/// `toku_sync_key_free`.
///
/// # Safety
/// `bytes` must point to `len` readable bytes; `out` must be a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_key_from_bytes(
    bytes: *const u8,
    len: usize,
    out: *mut *mut TokuSyncKey,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if bytes.is_null() || out.is_null() {
            set_last_error("null pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let slice = unsafe { std::slice::from_raw_parts(bytes, len) };
        match SyncKey::from_exported_bytes(slice) {
            Ok(key) => {
                unsafe { *out = TokuSyncKey::boxed(key) };
                TokuStatus::Ok
            }
            Err(_) => {
                set_last_error("a sync key is 32 bytes");
                TokuStatus::ErrorInvalidArgument
            }
        }
    }))
}

/// Copy the key's 32 bytes into `out`, to write the Keychain item. Nothing else should use it.
///
/// # Safety
/// `key` must come from this library and not be freed; `out` must point to `len` writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_key_export(
    key: *const TokuSyncKey,
    out: *mut u8,
    len: usize,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if key.is_null() || out.is_null() {
            set_last_error("null pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let bytes = unsafe { &*key }.key.as_exported_bytes();
        if len != bytes.len() {
            set_last_error("the export buffer must be 32 bytes");
            return TokuStatus::ErrorInvalidArgument;
        }
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
        TokuStatus::Ok
    }))
}

/// Free a key handle, zeroizing the key. Null is a no-op.
///
/// # Safety
/// `key` must be null or come from this library, and not be used afterwards.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_sync_key_free(key: *mut TokuSyncKey) {
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        if !key.is_null() {
            drop(unsafe { Box::from_raw(key) });
        }
    }));
}

/// Where this library is in sync enrollment: `{"state", "library_id"?, "reason",
/// "user_actions"}`. Free `*out_json` with `toku_free_string`.
///
/// # Safety
/// `db` must be a handle from `toku_open`; `out_json` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_enrollment_state(
    db: *mut TokuDb,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        acquire_db!(db => handle);
        match load_enrollment(handle) {
            Ok(enrollment) => write_json(&state_json(&enrollment), out_json),
            Err(e) => db_status(e, "couldn't read sync enrollment"),
        }
    }))
}

/// Apply one enrollment event (`event_json`, see the contract) in one transaction. `key` is the
/// key that came with the event (a Keychain read or a decoded kit), or null. Writes the new
/// state and the actions to perform, in order. An unknown event is `ErrorInvalidArgument` and
/// changes nothing.
///
/// # Safety
/// `db` must be a handle from `toku_open`; `event_json` a valid NUL-terminated string; `key`
/// null or a live key handle; `out_json` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_enrollment_apply(
    db: *mut TokuDb,
    event_json: *const c_char,
    key: *const TokuSyncKey,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_json.is_null() {
            set_last_error("null out_json pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let event: Event = match unsafe { cstr_to_str(event_json) }.and_then(|json| {
            serde_json::from_str(json).map_err(|_| TokuStatus::ErrorInvalidArgument)
        }) {
            Ok(event) => event,
            Err(status) => {
                // Never echo the input: an event never holds key material, but be strict.
                set_last_error("not a sync enrollment event");
                return status;
            }
        };
        let event_key = (!key.is_null()).then(|| &unsafe { &*key }.key);
        let token = db as usize;
        acquire_db!(db => handle);
        apply(handle, token, &event, event_key, out_json)
    }))
}

fn apply(
    handle: &Database,
    token: usize,
    event: &Event,
    event_key: Option<&SyncKey>,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    let applied = match apply_enrollment_event(handle, event, event_key) {
        Ok(applied) => applied,
        Err(e) => return db_status(e, "couldn't apply the sync enrollment event"),
    };
    let outcome = applied.outcome;
    {
        let mut keys = lock(held_keys());
        match outcome.key {
            KeyChange::Unchanged => {}
            KeyChange::GenerateNew => {
                if let Some(new_key) = applied.new_key {
                    keys.insert(token, new_key);
                }
            }
            KeyChange::Adopt => {
                if let Some(key) = event_key {
                    keys.insert(token, copy_key(key));
                }
            }
            KeyChange::Discard => {
                keys.remove(&token);
            }
        }
    }
    let json = EnrollmentJson {
        state: outcome.next.state,
        library_id: outcome.next.library_id,
        reason: outcome.reason,
        user_actions: outcome.user_actions,
        actions: Some(outcome.actions),
    };
    write_json(&json, out_json)
}

/// A copy of the key the core holds for this database handle (a new library's key, or the
/// adopted one), for `store_key` and for sync. `ErrorNotFound` when none is held. Free it with
/// `toku_sync_key_free`.
///
/// # Safety
/// `db` must be a handle from `toku_open`; `out` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_enrollment_key(
    db: *mut TokuDb,
    out: *mut *mut TokuSyncKey,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out.is_null() {
            set_last_error("out pointer is null");
            return TokuStatus::ErrorNullPointer;
        }
        if let Err(status) = lookup(db) {
            return status;
        }
        match held_key_copy(db) {
            Some(key) => {
                unsafe { *out = TokuSyncKey::boxed(key) };
                TokuStatus::Ok
            }
            None => {
                set_last_error("no sync key is held for this library");
                TokuStatus::ErrorNotFound
            }
        }
    }))
}

/// `toku_recovery_kit_render` output.
#[derive(Serialize)]
struct KitJson {
    code: String,
    library_short_id: String,
    created_at: String,
    document: String,
}

/// Why a typed kit was refused (`toku_recovery_kit_decode`).
#[derive(Serialize)]
struct KitErrorJson {
    /// `kit_typo`, `kit_newer_version`, or `not_a_kit`.
    error: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    group: Option<usize>,
    message: String,
}

/// Render the recovery kit for `key` (`kind` is `"text"` or `"html"`): `{"code",
/// "library_short_id", "created_at", "document"}`. Only while the library waits for the reader
/// to confirm they kept the kit (D2 A: shown once); afterwards `ErrorInvalidArgument` ("already
/// shown"). The key must belong to the library.
///
/// # Safety
/// `key` must be a live key handle; `db` a handle from `toku_open`; `kind` a valid
/// NUL-terminated string; `out_json` a valid pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_recovery_kit_render(
    key: *const TokuSyncKey,
    db: *mut TokuDb,
    kind: *const c_char,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if key.is_null() || out_json.is_null() {
            set_last_error("null pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let html = match unsafe { cstr_to_str(kind) } {
            Ok("text") => false,
            Ok("html") => true,
            Ok(_) => {
                set_last_error("the kit kind is \"text\" or \"html\"");
                return TokuStatus::ErrorInvalidArgument;
            }
            Err(status) => return status,
        };
        let key = &unsafe { &*key }.key;
        acquire_db!(db => handle);
        let enrollment = match load_enrollment(handle) {
            Ok(e) => e,
            Err(e) => return db_status(e, "couldn't read sync enrollment"),
        };
        let (Some(library_id), Some(check_value)) =
            (enrollment.library_id, enrollment.check_value.as_deref())
        else {
            set_last_error("The recovery kit was already shown.");
            return TokuStatus::ErrorInvalidArgument;
        };
        if enrollment.state != State::AwaitingKitConfirmation {
            set_last_error("The recovery kit was already shown.");
            return TokuStatus::ErrorInvalidArgument;
        }
        if verify_sync_key_check(key, &library_id, check_value) != KeyCheck::Verified {
            set_last_error("This key doesn't belong to the library.");
            return TokuStatus::ErrorInvalidArgument;
        }
        let doc = recovery_kit::render(key, &library_id, Utc::now());
        write_json(
            &KitJson {
                code: doc.code,
                library_short_id: doc.library_short_id,
                created_at: doc.created_at,
                document: if html { doc.html } else { doc.text },
            },
            out_json,
        )
    }))
}

/// Decode a typed recovery kit into a key handle (`*out_key`; free it with
/// `toku_sync_key_free`). A refused kit returns `ErrorInvalidArgument` and writes `{"error",
/// "group"?, "message"}` to `*out_json` (free with `toku_free_string`); `error` is `kit_typo`,
/// `kit_newer_version`, or `not_a_kit`. Nothing about the typed code is echoed back.
///
/// # Safety
/// `code` must be a valid NUL-terminated string; `out_key` and `out_json` valid pointers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn toku_recovery_kit_decode(
    code: *const c_char,
    out_key: *mut *mut TokuSyncKey,
    out_json: *mut *mut c_char,
) -> TokuStatus {
    ffi_guard(AssertUnwindSafe(|| {
        clear_last_error();
        if out_key.is_null() || out_json.is_null() {
            set_last_error("null pointer");
            return TokuStatus::ErrorNullPointer;
        }
        let code = match unsafe { cstr_to_str(code) } {
            Ok(code) => code,
            Err(status) => return status,
        };
        match recovery_kit::decode(code) {
            Ok(key) => {
                unsafe { *out_key = TokuSyncKey::boxed(key) };
                TokuStatus::Ok
            }
            Err(error) => {
                let (kind, group) = match error {
                    KitError::Typo { group } => ("kit_typo", group),
                    KitError::NewerVersion => ("kit_newer_version", None),
                    KitError::NotAKit => ("not_a_kit", None),
                };
                let message = error.to_string();
                set_last_error(&message);
                let status = write_json(
                    &KitErrorJson {
                        error: kind,
                        group,
                        message,
                    },
                    out_json,
                );
                if matches!(status, TokuStatus::Ok) {
                    TokuStatus::ErrorInvalidArgument
                } else {
                    status
                }
            }
        }
    }))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::{toku_close, toku_free_string, toku_last_error, toku_open};
    use std::ffi::{CStr, CString};

    pub(crate) struct TestDb {
        pub db: *mut TokuDb,
        _dir: tempfile::TempDir,
    }

    impl Drop for TestDb {
        fn drop(&mut self) {
            unsafe { toku_close(self.db) };
        }
    }

    pub(crate) fn open() -> TestDb {
        let dir = tempfile::tempdir().unwrap();
        let path = CString::new(dir.path().join("library.db").to_str().unwrap()).unwrap();
        let mut db: *mut TokuDb = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_open(path.as_ptr(), &mut db) },
            TokuStatus::Ok
        ));
        TestDb { db, _dir: dir }
    }

    pub(crate) fn take_json(ptr: *mut c_char) -> serde_json::Value {
        let text = unsafe { CStr::from_ptr(ptr) }.to_str().unwrap().to_string();
        unsafe { toku_free_string(ptr) };
        serde_json::from_str(&text).unwrap()
    }

    pub(crate) fn apply_json(
        db: *mut TokuDb,
        event: &str,
        key: *const TokuSyncKey,
    ) -> (TokuStatus, Option<serde_json::Value>) {
        let event = CString::new(event).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_enrollment_apply(db, event.as_ptr(), key, &mut out) };
        let json = (!out.is_null()).then(|| take_json(out));
        (status, json)
    }

    pub(crate) fn state(db: *mut TokuDb) -> serde_json::Value {
        let mut out: *mut c_char = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_enrollment_state(db, &mut out) },
            TokuStatus::Ok
        ));
        take_json(out)
    }

    fn last_error() -> String {
        let ptr = unsafe { toku_last_error() };
        if ptr.is_null() {
            return String::new();
        }
        unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned()
    }

    #[test]
    fn key_handle_lifecycle() {
        let mut key: *mut TokuSyncKey = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_sync_key_generate(&mut key) },
            TokuStatus::Ok
        ));
        let mut bytes = [0u8; 32];
        assert!(matches!(
            unsafe { toku_sync_key_export(key, bytes.as_mut_ptr(), 32) },
            TokuStatus::Ok
        ));
        assert!(matches!(
            unsafe { toku_sync_key_export(key, bytes.as_mut_ptr(), 16) },
            TokuStatus::ErrorInvalidArgument
        ));
        let mut again: *mut TokuSyncKey = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_sync_key_from_bytes(bytes.as_ptr(), 32, &mut again) },
            TokuStatus::Ok
        ));
        assert_eq!(unsafe { &*again }.key.as_exported_bytes(), &bytes[..]);
        assert!(matches!(
            unsafe { toku_sync_key_from_bytes(bytes.as_ptr(), 31, &mut again) },
            TokuStatus::ErrorInvalidArgument
        ));
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        assert!(!last_error().contains(&hex));
        unsafe {
            toku_sync_key_free(key);
            toku_sync_key_free(again);
            toku_sync_key_free(std::ptr::null_mut());
        }
    }

    #[test]
    fn state_and_apply_follow_the_json_contract() {
        let t = open();
        let start = state(t.db);
        assert_eq!(start["state"], "off");
        assert_eq!(start["reason"], "not_enrolled");
        assert_eq!(start["user_actions"], serde_json::json!(["turn_on"]));
        assert!(start.get("actions").is_none());

        let (status, json) = apply_json(t.db, r#"{"type":"turn_on"}"#, std::ptr::null());
        assert!(matches!(status, TokuStatus::Ok));
        let json = json.unwrap();
        assert_eq!(json["state"], "checking");
        assert_eq!(
            json["actions"],
            serde_json::json!([{"type": "check_account"}])
        );
        assert_eq!(state(t.db)["state"], "checking");
    }

    #[test]
    fn an_unknown_event_changes_nothing() {
        let t = open();
        let (status, json) = apply_json(t.db, r#"{"type":"explode"}"#, std::ptr::null());
        assert!(matches!(status, TokuStatus::ErrorInvalidArgument));
        assert!(json.is_none());
        assert_eq!(state(t.db)["state"], "off");
    }

    #[test]
    fn no_key_is_held_before_enrollment() {
        let t = open();
        let mut key: *mut TokuSyncKey = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_enrollment_key(t.db, &mut key) },
            TokuStatus::ErrorNotFound
        ));
    }

    /// Drive a fresh library to `awaiting_kit_confirmation` through the FFI.
    pub(crate) fn to_kit_confirmation(db: *mut TokuDb) {
        for event in [
            r#"{"type":"turn_on"}"#,
            r#"{"type":"account","status":"available","account_id":"_alice","environment":"production"}"#,
            r#"{"type":"remote","result":"none"}"#,
            r#"{"type":"key_stored","result":"ok"}"#,
            r#"{"type":"created","result":"created"}"#,
        ] {
            let (status, _) = apply_json(db, event, std::ptr::null());
            assert!(matches!(status, TokuStatus::Ok), "{event}");
        }
        assert_eq!(state(db)["state"], "awaiting_kit_confirmation");
    }

    fn render(key: *const TokuSyncKey, db: *mut TokuDb) -> (TokuStatus, Option<serde_json::Value>) {
        let kind = CString::new("text").unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_recovery_kit_render(key, db, kind.as_ptr(), &mut out) };
        (status, (!out.is_null()).then(|| take_json(out)))
    }

    #[test]
    fn kit_renders_only_until_confirmed() {
        let t = open();
        to_kit_confirmation(t.db);
        let mut key: *mut TokuSyncKey = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_enrollment_key(t.db, &mut key) },
            TokuStatus::Ok
        ));

        let (status, json) = render(key, t.db);
        assert!(matches!(status, TokuStatus::Ok));
        let json = json.unwrap();
        let code = json["code"].as_str().unwrap().to_string();
        assert!(code.starts_with("TKS1-"));
        assert_eq!(json["library_short_id"].as_str().unwrap().len(), 8);
        assert!(json["document"].as_str().unwrap().contains(&code));

        // The kit decodes back to the held key.
        let c = CString::new(code).unwrap();
        let mut decoded: *mut TokuSyncKey = std::ptr::null_mut();
        let mut err: *mut c_char = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_recovery_kit_decode(c.as_ptr(), &mut decoded, &mut err) },
            TokuStatus::Ok
        ));
        assert_eq!(
            unsafe { &*decoded }.key.as_exported_bytes(),
            unsafe { &*key }.key.as_exported_bytes()
        );

        let (status, _) = apply_json(t.db, r#"{"type":"kit_confirmed"}"#, std::ptr::null());
        assert!(matches!(status, TokuStatus::Ok));
        let (status, json) = render(key, t.db);
        assert!(matches!(status, TokuStatus::ErrorInvalidArgument));
        assert!(json.is_none());
        assert_eq!(last_error(), "The recovery kit was already shown.");

        // A key that isn't the library's isn't rendered either.
        let t2 = open();
        to_kit_confirmation(t2.db);
        let (status, _) = render(decoded, t2.db);
        assert!(matches!(status, TokuStatus::ErrorInvalidArgument));
        unsafe {
            toku_sync_key_free(key);
            toku_sync_key_free(decoded);
        }
    }

    #[test]
    fn a_refused_kit_says_why_without_echoing_it() {
        let cases = [
            ("TKS1-AAAAA", "kit_typo"),
            ("TKS2-AAAAA", "kit_newer_version"),
            ("hello", "not_a_kit"),
        ];
        for (code, kind) in cases {
            let c = CString::new(code).unwrap();
            let mut key: *mut TokuSyncKey = std::ptr::null_mut();
            let mut out: *mut c_char = std::ptr::null_mut();
            let status = unsafe { toku_recovery_kit_decode(c.as_ptr(), &mut key, &mut out) };
            assert!(matches!(status, TokuStatus::ErrorInvalidArgument), "{code}");
            assert!(key.is_null());
            let json = take_json(out);
            assert_eq!(json["error"], kind);
            assert!(!json["message"].as_str().unwrap().contains(code));
        }
    }
}
