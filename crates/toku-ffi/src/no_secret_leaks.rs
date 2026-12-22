//! FR-015, SC-005 (#273): the sync key and the recovery kit code never leave the key handle
//! and the kit view. The creation, join, kit, and account paths run through the C API; then
//! every JSON output, every `toku_last_error` text, the database files, a backup, and the
//! exports are scanned for the key (raw, hex, base64, base32) and the kit code. The FFI has no
//! logger: what it reports goes through those outputs and error texts.
//!
//! A unit-test module because `toku-ffi` builds only `cdylib` and `staticlib`, which an
//! integration test in `tests/` can't link.

use std::ffi::{CStr, CString, c_char};
use std::path::{Path, PathBuf};

use crate::TokuDb;
use crate::TokuStatus;
use crate::backup::{TokuBackupKey, toku_export_library};
use crate::backup::{toku_backup_key_free, toku_backup_key_new, toku_backup_write};
use crate::enrollment::{
    TokuSyncKey, toku_enrollment_apply, toku_enrollment_key, toku_enrollment_state,
    toku_recovery_kit_decode, toku_recovery_kit_render, toku_sync_key_export, toku_sync_key_free,
};
use crate::{toku_close, toku_free_string, toku_last_error, toku_open};

/// Everything the C API handed back, as text.
#[derive(Default)]
struct Outputs(Vec<String>);

impl Outputs {
    fn take(&mut self, ptr: *mut c_char) -> Option<serde_json::Value> {
        if ptr.is_null() {
            return None;
        }
        let text = unsafe { CStr::from_ptr(ptr) }
            .to_string_lossy()
            .into_owned();
        unsafe { toku_free_string(ptr) };
        self.0.push(text.clone());
        serde_json::from_str(&text).ok()
    }

    fn last_error(&mut self) {
        let ptr = unsafe { toku_last_error() };
        if !ptr.is_null() {
            let text = unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned();
            self.0.push(text);
        }
    }

    fn apply(
        &mut self,
        db: *mut TokuDb,
        event: &str,
        key: *const TokuSyncKey,
    ) -> serde_json::Value {
        let event = CString::new(event).unwrap();
        let mut out: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_enrollment_apply(db, event.as_ptr(), key, &mut out) };
        self.last_error();
        assert!(matches!(status, TokuStatus::Ok), "{event:?}");
        let json = self.take(out).unwrap();
        let mut state: *mut c_char = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_enrollment_state(db, &mut state) },
            TokuStatus::Ok
        ));
        self.take(state);
        json
    }

    fn decode(&mut self, code: &str) -> (TokuStatus, *mut TokuSyncKey) {
        let code = CString::new(code).unwrap();
        let mut key: *mut TokuSyncKey = std::ptr::null_mut();
        let mut out: *mut c_char = std::ptr::null_mut();
        let status = unsafe { toku_recovery_kit_decode(code.as_ptr(), &mut key, &mut out) };
        self.last_error();
        self.take(out);
        (status, key)
    }
}

/// A library database with one book, opened through the C API.
fn open_library(dir: &Path, name: &str) -> (*mut TokuDb, PathBuf) {
    let path = dir.join(name);
    {
        let db = toku_db::Database::open(&path).unwrap();
        toku_db::BookRepository::new(&db)
            .create_book(&toku_core::Book::new("Dune"))
            .unwrap();
    }
    let c_path = CString::new(path.to_str().unwrap()).unwrap();
    let mut db: *mut TokuDb = std::ptr::null_mut();
    assert!(matches!(
        unsafe { toku_open(c_path.as_ptr(), &mut db) },
        TokuStatus::Ok
    ));
    (db, path)
}

fn held_key(db: *mut TokuDb) -> *mut TokuSyncKey {
    let mut key: *mut TokuSyncKey = std::ptr::null_mut();
    assert!(matches!(
        unsafe { toku_enrollment_key(db, &mut key) },
        TokuStatus::Ok
    ));
    assert!(!key.is_null());
    key
}

fn key_bytes(key: *const TokuSyncKey) -> Vec<u8> {
    let mut bytes = [0u8; 32];
    assert!(matches!(
        unsafe { toku_sync_key_export(key, bytes.as_mut_ptr(), 32) },
        TokuStatus::Ok
    ));
    bytes.to_vec()
}

/// RFC 4648 base32 without padding (the kit's alphabet).
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0);
    for &b in bytes {
        buffer = (buffer << 8) | u32::from(b);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn base64(bytes: &[u8], alphabet: &[u8; 64], pad: bool) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, &b)| n | (u32::from(b) << (16 - 8 * i)));
        for i in 0..=chunk.len() {
            out.push(alphabet[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
        if pad {
            out.extend(std::iter::repeat_n('=', 3 - chunk.len()));
        }
    }
    out
}

/// Every text form of the key, and the kit code as shown and as typed without dashes.
fn secret_forms(key: &[u8], kit_code: &str) -> Vec<String> {
    const STANDARD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    let mut forms = vec![
        hex.clone(),
        hex.to_uppercase(),
        base64(key, STANDARD, true),
        base64(key, STANDARD, false),
        base64(key, URL, false),
        base32(key),
        base32(key).to_lowercase(),
        kit_code.to_string(),
        kit_code.replace('-', ""),
    ];
    // The kit's key symbols alone (after "TKS1", before the two check symbols).
    let compact = kit_code.replace('-', "");
    forms.push(compact[4..compact.len() - 2].to_string());
    forms
}

fn assert_clean(what: &str, haystack: &[u8], raw_key: &[u8], forms: &[String]) {
    assert!(
        !haystack.windows(raw_key.len()).any(|w| w == raw_key),
        "{what} holds the raw key"
    );
    let text = String::from_utf8_lossy(haystack);
    for form in forms {
        assert!(!text.contains(form.as_str()), "{what} holds {form}");
    }
}

/// Every file in `dir` (the databases with their WAL and SHM files, backups, exports).
fn files_in(dir: &Path) -> Vec<(String, Vec<u8>)> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_file())
        .map(|p| (p.display().to_string(), std::fs::read(&p).unwrap()))
        .collect()
}

#[test]
fn the_key_and_kit_never_leak() {
    let dir = tempfile::tempdir().unwrap();
    let mut out = Outputs::default();

    // Device A creates the library (US1).
    let (a, a_path) = open_library(dir.path(), "a.db");
    out.apply(a, r#"{"type":"turn_on"}"#, std::ptr::null());
    out.apply(
        a,
        r#"{"type":"account","status":"available","account_id":"_alice","environment":"production"}"#,
        std::ptr::null(),
    );
    out.apply(a, r#"{"type":"remote","result":"none"}"#, std::ptr::null());
    let stored = out.apply(
        a,
        r#"{"type":"key_stored","result":"ok"}"#,
        std::ptr::null(),
    );
    let create = &stored["actions"][0];
    let (library, check) = (
        create["library_id"].as_str().unwrap().to_string(),
        create["check_value"].as_str().unwrap().to_string(),
    );
    out.apply(
        a,
        r#"{"type":"created","result":"created"}"#,
        std::ptr::null(),
    );

    let key = held_key(a);
    let raw_key = key_bytes(key);
    // The kit view is the one place the code is shown; its output isn't scanned.
    let kind = CString::new("text").unwrap();
    let mut kit: *mut c_char = std::ptr::null_mut();
    assert!(matches!(
        unsafe { toku_recovery_kit_render(key, a, kind.as_ptr(), &mut kit) },
        TokuStatus::Ok
    ));
    let kit_text = unsafe { CStr::from_ptr(kit) }
        .to_string_lossy()
        .into_owned();
    unsafe { toku_free_string(kit) };
    let kit_json: serde_json::Value = serde_json::from_str(&kit_text).unwrap();
    let code = kit_json["code"].as_str().unwrap().to_string();
    out.last_error();
    out.apply(a, r#"{"type":"kit_confirmed"}"#, std::ptr::null());
    // Rendering again is refused once confirmed.
    let mut again: *mut c_char = std::ptr::null_mut();
    unsafe { toku_recovery_kit_render(key, a, kind.as_ptr(), &mut again) };
    out.last_error();
    out.take(again);

    // Device B joins without the Keychain item and types the kit (US2, US3).
    let (b, _) = open_library(dir.path(), "b.db");
    out.apply(b, r#"{"type":"turn_on"}"#, std::ptr::null());
    out.apply(
        b,
        r#"{"type":"account","status":"available","account_id":"_alice","environment":"production"}"#,
        std::ptr::null(),
    );
    let remote = format!(
        r#"{{"type":"remote","result":"library","library_id":"{library}","check_value":"{check}"}}"#
    );
    // B holds a book, so it's refused first; the same flow with the book removed joins.
    out.apply(b, &remote, std::ptr::null());
    let (b2, _) = {
        let path = dir.path().join("b2.db");
        let c_path = CString::new(path.to_str().unwrap()).unwrap();
        let mut db: *mut TokuDb = std::ptr::null_mut();
        assert!(matches!(
            unsafe { toku_open(c_path.as_ptr(), &mut db) },
            TokuStatus::Ok
        ));
        (db, path)
    };
    out.apply(b2, r#"{"type":"turn_on"}"#, std::ptr::null());
    out.apply(
        b2,
        r#"{"type":"account","status":"available","account_id":"_alice","environment":"production"}"#,
        std::ptr::null(),
    );
    out.apply(b2, &remote, std::ptr::null());
    out.apply(
        b2,
        r#"{"type":"keychain","result":"not_found"}"#,
        std::ptr::null(),
    );

    // A typo, something that isn't a kit, and another library's kit: refused, nothing leaks.
    let mut typo: Vec<char> = code.chars().collect();
    typo[7] = if typo[7] == 'A' { 'B' } else { 'A' };
    let (status, _) = out.decode(&typo.into_iter().collect::<String>());
    assert!(matches!(status, TokuStatus::ErrorInvalidArgument));
    let (status, _) = out.decode("not a kit");
    assert!(matches!(status, TokuStatus::ErrorInvalidArgument));
    let other_code =
        toku_core::crypto::recovery_kit::encode(&toku_core::SyncKey::generate().unwrap());
    let (status, other) = out.decode(&other_code);
    assert!(matches!(status, TokuStatus::Ok));
    let refused = out.apply(b2, r#"{"type":"kit_entered"}"#, other);
    assert_eq!(refused["reason"], "kit_wrong_library");
    unsafe { toku_sync_key_free(other) };

    let (status, typed) = out.decode(&code.to_lowercase());
    assert!(matches!(status, TokuStatus::Ok));
    let enrolled = out.apply(b2, r#"{"type":"kit_entered"}"#, typed);
    assert_eq!(enrolled["state"], "enrolled");
    unsafe { toku_sync_key_free(typed) };

    // Account changes, turning off and on (US4, US5).
    out.apply(
        a,
        r#"{"type":"account","status":"available","account_id":"_bob","environment":"production"}"#,
        std::ptr::null(),
    );
    out.apply(
        a,
        r#"{"type":"account","status":"no_account"}"#,
        std::ptr::null(),
    );
    out.apply(a, r#"{"type":"turn_off"}"#, std::ptr::null());
    out.apply(a, r#"{"type":"turn_on"}"#, std::ptr::null());

    // A backup and the exports of the library that created the key.
    let passphrase = CString::new("correct horse battery staple").unwrap();
    let mut backup_key: *mut TokuBackupKey = std::ptr::null_mut();
    assert!(matches!(
        unsafe { toku_backup_key_new(passphrase.as_ptr(), &mut backup_key) },
        TokuStatus::Ok
    ));
    let backup = CString::new(dir.path().join("a.tokubackup").to_str().unwrap()).unwrap();
    let mut written: *mut c_char = std::ptr::null_mut();
    assert!(matches!(
        unsafe { toku_backup_write(a, backup_key, backup.as_ptr(), &mut written) },
        TokuStatus::Ok
    ));
    out.take(written);
    unsafe { toku_backup_key_free(backup_key) };
    for format in ["json", "csv"] {
        let f = CString::new(format).unwrap();
        let path = CString::new(
            dir.path()
                .join(format!("export.{format}"))
                .to_str()
                .unwrap(),
        )
        .unwrap();
        assert!(matches!(
            unsafe { toku_export_library(a, f.as_ptr(), path.as_ptr()) },
            TokuStatus::Ok
        ));
        out.last_error();
    }
    // The plaintext canonical backup (what the encrypted backup holds).
    let canonical = {
        let db = toku_db::Database::open(&a_path).unwrap();
        serde_json::to_vec(&toku_db::LibraryIo::new(&db).export_library().unwrap()).unwrap()
    };

    unsafe {
        toku_sync_key_free(key);
        toku_close(a);
        toku_close(b);
        toku_close(b2);
    }

    let forms = secret_forms(&raw_key, &code);
    assert!(
        out.0.len() > 30,
        "the scenario produced {} outputs",
        out.0.len()
    );
    for (i, text) in out.0.iter().enumerate() {
        assert_clean(&format!("output {i}"), text.as_bytes(), &raw_key, &forms);
    }
    assert_clean("the canonical backup", &canonical, &raw_key, &forms);
    let files = files_in(dir.path());
    assert!(files.iter().any(|(name, _)| name.ends_with("a.db")));
    assert!(files.iter().any(|(name, _)| name.ends_with(".tokubackup")));
    assert!(files.iter().any(|(name, _)| name.ends_with("export.csv")));
    for (name, bytes) in &files {
        assert_clean(name, bytes, &raw_key, &forms);
    }
}

/// The scan itself finds each form (so a clean result means something).
#[test]
fn the_scan_finds_every_form() {
    let key: Vec<u8> = (0u8..32).collect();
    let code = toku_core::crypto::recovery_kit::encode(
        &toku_core::SyncKey::from_exported_bytes(&key).unwrap(),
    );
    assert_eq!(
        code,
        "TKS1-AAAQE-AYEAU-DAOCA-JBIFQ-YDIOB-4IBCE-QTCQK-RMFYY-DENBW-HA5DY-PQJ7"
    );
    assert!(code.replace('-', "")[4..].starts_with(&base32(&key)));
    let forms = secret_forms(&key, &code);
    for form in &forms {
        let leaked = format!("noise {form} noise");
        let caught =
            std::panic::catch_unwind(|| assert_clean("probe", leaked.as_bytes(), &key, &forms));
        assert!(caught.is_err(), "{form} wasn't caught");
    }
    let raw = [b"xx".as_slice(), &key, b"yy"].concat();
    assert!(std::panic::catch_unwind(|| assert_clean("raw", &raw, &key, &forms)).is_err());
}
