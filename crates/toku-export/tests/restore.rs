//! Staged restore (R-12): verified staging, journaled swap, commit, rollback, and recovery
//! after an interruption at each point of the swap.

use std::fs;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;
use toku_core::SyncKey;
use toku_core::backup_schema::{BackupKdf, LibraryData};
use toku_db::{Database, LibraryIo};
use toku_export::export_backup_with_kdf;
use toku_export::restore::{
    RestoreRecovery, commit_restore, install_restore, recover_restore, rollback_restore,
    stage_restore, staged_path,
};

const PASSPHRASE: &str = "correct horse battery staple";

struct Fixture {
    _tmp: tempfile::TempDir,
    dir: PathBuf,
    library: PathBuf,
    backup: PathBuf,
    key: SyncKey,
    /// The library in the backup.
    backed_up: LibraryData,
}

fn today() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 4, 15).unwrap()
}

/// A demo library backed up with a passphrase, then changed (one book deleted, one added), with
/// sync configured, so a restore visibly replaces it.
fn fixture() -> Fixture {
    let tmp = tempfile::TempDir::new().unwrap();
    let dir = tmp.path().join("data");
    fs::create_dir_all(&dir).unwrap();
    let library = dir.join("library.db");
    toku_db::fixtures::create_demo_library(&library, today()).unwrap();

    let backup = tmp.path().join("toku.tokubackup");
    let kdf = BackupKdf::generate().unwrap();
    let key = kdf.derive_key(PASSPHRASE).unwrap();
    let db = Database::open(&library).unwrap();
    let backed_up = LibraryIo::new(&db).export_library().unwrap();
    let summary = export_backup_with_kdf(&db, &dir, &backup, &key, kdf).unwrap();
    assert!(summary.encrypted);
    assert_eq!(summary.counts.books, backed_up.books.len());

    // Change the library after the backup.
    db.conn
        .execute("DELETE FROM books WHERE title = 'Dune'", [])
        .unwrap();
    db.conn
        .execute(
            "INSERT INTO books (id, title, format, status, created_at, updated_at, search_text)
             VALUES ('after', 'Added After', 'physical', 'want-to-read',
                     '2026-04-16T00:00:00Z', '2026-04-16T00:00:00Z', 'Added After')",
            [],
        )
        .unwrap();
    drop(db);

    fs::write(
        dir.join("config.toml"),
        "default_format = \"json\"\n\n[sync]\nserver = \"https://sync.example.com\"\n\
         library_id = \"lib-1\"\ndevice_id = \"dev-1\"\ndevice_name = \"Mac\"\n\
         encryption = true\n",
    )
    .unwrap();
    fs::create_dir_all(dir.join("sync")).unwrap();
    fs::write(dir.join("sync/tokens.json"), "{}").unwrap();

    Fixture {
        _tmp: tmp,
        dir,
        library,
        backup,
        key,
        backed_up,
    }
}

fn export(path: &Path) -> LibraryData {
    let db = Database::open_existing(path).unwrap();
    LibraryIo::new(&db).export_library().unwrap()
}

fn has_book(path: &Path, title: &str) -> bool {
    export(path).books.iter().any(|b| b.title == title)
}

#[test]
fn backup_restore_round_trip_is_lossless_and_turns_sync_off() {
    let f = fixture();
    let before = export(&f.library);
    assert_ne!(before, f.backed_up);

    let staged = stage_restore(&f.backup, Some(&f.key), &f.library).unwrap();
    assert_eq!(staged.counts, f.backed_up.counts());
    assert!(staged.encrypted);
    assert_eq!(
        export(&f.library),
        before,
        "staging doesn't touch the library"
    );

    install_restore(&f.library).unwrap();
    assert_eq!(export(&f.library), f.backed_up, "canonical comparison");
    commit_restore(&f.library).unwrap();

    assert_eq!(export(&f.library), f.backed_up);
    assert!(!staged_path(&f.library).exists());
    assert!(!f.dir.join("restore-previous").exists());
    assert!(!f.dir.join("restore-journal.json").exists());
    // Sync is off and its credentials are gone; other settings stay.
    let config = toku_core::TokuConfig::load(&f.dir).unwrap();
    assert!(config.sync.is_none());
    assert_eq!(config.default_format, "json");
    assert!(!f.dir.join("sync").exists());
    // The restored library has no sync enrollment.
    let db = Database::open_existing(&f.library).unwrap();
    let devices: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM sync_device", [], |r| r.get(0))
        .unwrap();
    assert_eq!(devices, 0);
    assert_eq!(recover_restore(&f.library).unwrap(), RestoreRecovery::None);
}

#[test]
fn a_wrong_passphrase_stages_nothing() {
    let f = fixture();
    let wrong = BackupKdf::generate().unwrap().derive_key("wrong").unwrap();
    assert!(stage_restore(&f.backup, Some(&wrong), &f.library).is_err());
    assert!(stage_restore(&f.backup, None, &f.library).is_err());
    assert!(!staged_path(&f.library).exists());
    assert!(has_book(&f.library, "Added After"));
}

#[test]
fn installing_while_the_library_is_open_changes_nothing() {
    let f = fixture();
    stage_restore(&f.backup, Some(&f.key), &f.library).unwrap();
    let open = Database::open_existing(&f.library).unwrap();
    open.conn
        .execute("UPDATE books SET rating = 4 WHERE id = 'after'", [])
        .unwrap();

    let err = install_restore(&f.library).unwrap_err();
    assert!(err.to_string().contains("still open"), "{err}");
    drop(open);
    assert!(has_book(&f.library, "Added After"));
    assert!(!f.dir.join("restore-journal.json").exists());
    assert!(staged_path(&f.library).exists(), "kept for another attempt");
    install_restore(&f.library).unwrap();
    commit_restore(&f.library).unwrap();
    assert_eq!(export(&f.library), f.backed_up);
}

#[test]
fn an_installed_restore_can_be_rolled_back() {
    let f = fixture();
    let before = export(&f.library);
    stage_restore(&f.backup, Some(&f.key), &f.library).unwrap();
    install_restore(&f.library).unwrap();

    rollback_restore(&f.library).unwrap();
    assert_eq!(export(&f.library), before);
    assert!(toku_core::TokuConfig::load(&f.dir).unwrap().sync.is_some());
    assert!(f.dir.join("sync/tokens.json").exists());
    assert!(!f.dir.join("restore-previous").exists());
    assert!(!staged_path(&f.library).exists());
}

#[test]
fn an_installed_restore_found_at_launch_is_kept() {
    let f = fixture();
    stage_restore(&f.backup, Some(&f.key), &f.library).unwrap();
    install_restore(&f.library).unwrap();

    assert_eq!(
        recover_restore(&f.library).unwrap(),
        RestoreRecovery::Installed
    );
    commit_restore(&f.library).unwrap();
    assert_eq!(export(&f.library), f.backed_up);
}

/// An interruption while the files moved, at each point: the previous library comes back.
#[test]
fn an_interrupted_swap_is_undone_at_launch() {
    for moved in 0..=3 {
        let f = fixture();
        let before = export(&f.library);
        stage_restore(&f.backup, Some(&f.key), &f.library).unwrap();

        // Reproduce install_restore's steps up to `moved`, then "crash".
        let previous = f.dir.join("restore-previous");
        fs::write(
            f.dir.join("restore-journal.json"),
            r#"{"phase":"swapping","library":"library.db"}"#,
        )
        .unwrap();
        fs::create_dir(&previous).unwrap();
        if moved >= 1 {
            fs::rename(&f.library, previous.join("library.db")).unwrap();
        }
        if moved >= 2 {
            fs::rename(f.dir.join("config.toml"), previous.join("config.toml")).unwrap();
            fs::write(f.dir.join("config.toml"), "default_format = \"json\"\n").unwrap();
            fs::rename(f.dir.join("sync"), previous.join("sync")).unwrap();
        }
        if moved >= 3 {
            fs::rename(staged_path(&f.library), &f.library).unwrap();
        }

        assert_eq!(
            recover_restore(&f.library).unwrap(),
            RestoreRecovery::RolledBack,
            "step {moved}"
        );
        assert_eq!(export(&f.library), before, "step {moved}");
        assert!(
            toku_core::TokuConfig::load(&f.dir).unwrap().sync.is_some(),
            "step {moved}"
        );
        assert!(f.dir.join("sync/tokens.json").exists(), "step {moved}");
        assert!(!previous.exists(), "step {moved}");
        assert!(!staged_path(&f.library).exists(), "step {moved}");
        assert!(!f.dir.join("restore-journal.json").exists(), "step {moved}");
    }
}

#[test]
fn an_abandoned_staged_file_is_removed_at_launch() {
    let f = fixture();
    stage_restore(&f.backup, Some(&f.key), &f.library).unwrap();
    assert_eq!(recover_restore(&f.library).unwrap(), RestoreRecovery::None);
    assert!(!staged_path(&f.library).exists());
    assert!(has_book(&f.library, "Added After"));
}
