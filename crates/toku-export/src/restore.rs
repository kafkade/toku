//! Staged, verified, crash-safe restore of a canonical backup over the open library
//! (ADR-012 D3 "replace", R-12).
//!
//! The library is never written in place:
//!
//! 1. [`stage_restore`] decrypts the backup and restores it into a **new** database file
//!    beside the library (`<library>.restore-staged`), then verifies it: SQLite's integrity and
//!    foreign-key checks, and a canonical comparison (the staged library exported again must
//!    equal the backup's library exactly). Binaries in the archive are not extracted: covers
//!    are a per-device cache, and ebook files are dormant in the apps. The open library is
//!    untouched, so this can run while it is in use.
//! 2. With the library closed, [`install_restore`] swaps the files under a journal: the
//!    library (and its WAL/SHM), `config.toml`, and `sync/` move into `restore-previous/`, a
//!    copy of `config.toml` without sync goes back, and the staged file becomes the library.
//! 3. After the restored library opened, [`commit_restore`] deletes `restore-previous/`.
//!    [`rollback_restore`] puts everything back instead, and [`recover_restore`] (at launch)
//!    finishes or undoes an interrupted restore.
//!
//! **Sync:** a restored library has no sync enrollment (no device, op log, or cursors, and
//! no `[sync]` in `config.toml`; credentials in `sync/` stay behind and are deleted on
//! commit). Sync is off until the user turns it on again, so a restore never pushes the
//! replaced library over the remote one, or pulls the remote one into it.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use toku_core::backup_schema::BackupCounts;
use toku_core::crypto::SyncKey;
use toku_db::{Database, LibraryIo, RestoreMode};

use crate::ExportError;
use crate::backup::read_backup_data;

/// SQLite files that belong to a database, beside its main file.
const SIDECARS: [&str; 3] = ["-wal", "-shm", "-journal"];
const PREVIOUS_DIR: &str = "restore-previous";
const JOURNAL: &str = "restore-journal.json";
const CONFIG: &str = "config.toml";
const SYNC_DIR: &str = "sync";

/// A backup restored into a staged database and verified, ready to install.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StagedRestore {
    /// The staged database file.
    pub staged_path: PathBuf,
    /// When the backup was made (as recorded in it).
    pub created_at: String,
    /// Whether the backup was encrypted.
    pub encrypted: bool,
    /// What the restored library holds (checked against the backup's library).
    pub counts: BackupCounts,
}

/// What [`recover_restore`] found at launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RestoreRecovery {
    /// No restore was in progress.
    None,
    /// A restore was interrupted before the restored library was in place; the previous
    /// library is back.
    RolledBack,
    /// The restored library is in place but wasn't committed: open it, then call
    /// [`commit_restore`] (or [`rollback_restore`] if it doesn't open).
    Installed,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    /// Files are moving; the library may be the previous one, missing, or the staged one.
    Swapping,
    /// The staged library is the library; the previous files are in `restore-previous/`.
    Installed,
}

#[derive(Debug, Serialize, Deserialize)]
struct Journal {
    phase: Phase,
    /// File name of the library (inside its directory).
    library: String,
}

/// The staged database for `library_path`.
pub fn staged_path(library_path: &Path) -> PathBuf {
    let mut name = library_path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".restore-staged");
    library_path.with_file_name(name)
}

/// Restore `backup` into a new database beside `library_path` and verify it (see the module
/// docs). `key` decrypts a sealed backup. Replaces an earlier staged file; on failure nothing
/// is left behind. Doesn't touch the library.
pub fn stage_restore(
    backup: &Path,
    key: Option<&SyncKey>,
    library_path: &Path,
) -> Result<StagedRestore, ExportError> {
    let staged = staged_path(library_path);
    remove_database(&staged)?;
    match stage_into(backup, key, &staged) {
        Ok(result) => Ok(result),
        Err(e) => {
            let _ = remove_database(&staged);
            Err(e)
        }
    }
}

fn stage_into(
    backup: &Path,
    key: Option<&SyncKey>,
    staged: &Path,
) -> Result<StagedRestore, ExportError> {
    let file = fs::File::open(backup)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let (manifest, data) = read_backup_data(&mut archive, key)?;

    let db = Database::open(staged)?;
    LibraryIo::new(&db).restore_library(&data, RestoreMode::Replace)?;

    let integrity: String = db
        .conn
        .query_row("PRAGMA integrity_check", [], |r| r.get(0))
        .map_err(toku_db::DbError::from)?;
    if integrity != "ok" {
        return Err(verification(format!("integrity check: {integrity}")));
    }
    let broken_keys: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |r| {
            r.get(0)
        })
        .map_err(toku_db::DbError::from)?;
    if broken_keys > 0 {
        return Err(verification(format!(
            "{broken_keys} rows refer to missing rows"
        )));
    }
    if LibraryIo::new(&db).export_library()? != data {
        return Err(verification(
            "the restored library differs from the backup".to_string(),
        ));
    }

    // Leave a single, self-contained file to move into place.
    db.conn
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(toku_db::DbError::from)?;
    drop(db);

    Ok(StagedRestore {
        staged_path: staged.to_path_buf(),
        created_at: manifest.created_at,
        encrypted: manifest.encrypted,
        counts: data.counts(),
    })
}

fn verification(detail: String) -> ExportError {
    ExportError::Other(format!("the restored library didn't verify ({detail})"))
}

/// Delete a staged library that won't be installed (the user changed their mind).
pub fn discard_restore(library_path: &Path) -> Result<(), ExportError> {
    remove_database(&staged_path(library_path))
}

/// Put the staged library in place of `library_path`, which must be closed (no open
/// connections). Recovers an earlier interrupted restore first. On failure, everything is put
/// back. Afterwards, open the library, then call [`commit_restore`].
pub fn install_restore(library_path: &Path) -> Result<(), ExportError> {
    let staged = staged_path(library_path);
    if !staged.is_file() {
        return Err(ExportError::Other(
            "there is no staged restore to install".into(),
        ));
    }
    let dir = parent(library_path)?;
    if dir.join(JOURNAL).exists() {
        return Err(ExportError::Other(
            "an earlier restore wasn't finished; restart toku to recover it".into(),
        ));
    }

    // Only self-contained files move: fold any WAL into the library and the staged file.
    // Sidecars that remain mean a connection is still open.
    for path in [library_path, staged.as_path()] {
        if path.exists() {
            fold_wal(path)?;
        }
    }

    let library = file_name(library_path)?;
    write_journal(dir, Phase::Swapping, &library)?;
    match swap_in(library_path, &staged, dir) {
        Ok(()) => write_journal(dir, Phase::Installed, &library),
        Err(e) => {
            // Put everything back; the staged file stays for another attempt.
            restore_previous(library_path, dir, Some(&staged))?;
            Err(e)
        }
    }
}

fn swap_in(library_path: &Path, staged: &Path, dir: &Path) -> Result<(), ExportError> {
    let previous = dir.join(PREVIOUS_DIR);
    if previous.exists() {
        return Err(ExportError::Other(format!(
            "{} already exists from an earlier restore",
            previous.display()
        )));
    }
    fs::create_dir(&previous)?;

    move_database(library_path, &previous.join(file_name(library_path)?))?;
    let config = dir.join(CONFIG);
    if config.exists() {
        fs::rename(&config, previous.join(CONFIG))?;
        fs::write(
            &config,
            without_sync(&fs::read_to_string(previous.join(CONFIG))?),
        )?;
    }
    let sync = dir.join(SYNC_DIR);
    if sync.exists() {
        fs::rename(&sync, previous.join(SYNC_DIR))?;
    }
    move_database(staged, library_path)?;
    sync_dir(dir)
}

/// `config.toml` without its `[sync]` table; everything else is kept as written. A file that
/// doesn't parse is kept unchanged (sync can't read it either).
fn without_sync(config: &str) -> String {
    match config.parse::<toml::Table>() {
        Ok(mut table) => {
            if table.remove("sync").is_none() {
                return config.to_string();
            }
            toml::to_string(&table).unwrap_or_default()
        }
        Err(_) => config.to_string(),
    }
}

/// Finish an installed restore once the restored library has opened: delete the previous
/// library, settings, and sync credentials.
pub fn commit_restore(library_path: &Path) -> Result<(), ExportError> {
    let dir = parent(library_path)?;
    let previous = dir.join(PREVIOUS_DIR);
    if previous.exists() {
        fs::remove_dir_all(&previous)?;
    }
    remove_if_exists(&dir.join(JOURNAL))?;
    sync_dir(dir)
}

/// Undo an installed or interrupted restore: the previous library, settings, and sync
/// credentials go back, and the restored library is deleted. The library must be closed.
pub fn rollback_restore(library_path: &Path) -> Result<(), ExportError> {
    let dir = parent(library_path)?;
    restore_previous(library_path, dir, None)?;
    remove_database(&staged_path(library_path))?;
    Ok(())
}

/// At launch, before opening the library: finish or undo an interrupted restore, and delete
/// an abandoned staged file.
pub fn recover_restore(library_path: &Path) -> Result<RestoreRecovery, ExportError> {
    let dir = parent(library_path)?;
    let journal = match fs::read(dir.join(JOURNAL)) {
        Ok(bytes) => serde_json::from_slice::<Journal>(&bytes)
            .map_err(|e| ExportError::Malformed(format!("{JOURNAL}: {e}")))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            remove_database(&staged_path(library_path))?;
            return Ok(RestoreRecovery::None);
        }
        Err(e) => return Err(e.into()),
    };
    if journal.library != file_name(library_path)? {
        return Err(ExportError::Malformed(format!(
            "{JOURNAL} is for {}, not this library",
            journal.library
        )));
    }
    match journal.phase {
        Phase::Installed => Ok(RestoreRecovery::Installed),
        Phase::Swapping => {
            rollback_restore(library_path)?;
            Ok(RestoreRecovery::RolledBack)
        }
    }
}

/// Move the previous library, settings, and sync credentials back from `restore-previous/`.
/// Whatever is in their place goes to `keep_current_as` (the staged path) or is deleted.
fn restore_previous(
    library_path: &Path,
    dir: &Path,
    keep_current_as: Option<&Path>,
) -> Result<(), ExportError> {
    let previous = dir.join(PREVIOUS_DIR);
    if previous.exists() {
        let saved_library = previous.join(file_name(library_path)?);
        if saved_library.exists() {
            match keep_current_as {
                Some(staged) if library_path.exists() && !staged.exists() => {
                    move_database(library_path, staged)?
                }
                _ => remove_database(library_path)?,
            }
            move_database(&saved_library, library_path)?;
        }
        if previous.join(CONFIG).exists() {
            remove_if_exists(&dir.join(CONFIG))?;
            fs::rename(previous.join(CONFIG), dir.join(CONFIG))?;
        }
        if previous.join(SYNC_DIR).exists() {
            if dir.join(SYNC_DIR).exists() {
                fs::remove_dir_all(dir.join(SYNC_DIR))?;
            }
            fs::rename(previous.join(SYNC_DIR), dir.join(SYNC_DIR))?;
        }
        fs::remove_dir_all(&previous)?;
    }
    remove_if_exists(&dir.join(JOURNAL))?;
    sync_dir(dir)
}

fn write_journal(dir: &Path, phase: Phase, library: &str) -> Result<(), ExportError> {
    let tmp = dir.join(format!("{JOURNAL}.tmp"));
    let mut file = fs::File::create(&tmp)?;
    file.write_all(&serde_json::to_vec(&Journal {
        phase,
        library: library.to_string(),
    })?)?;
    file.sync_all()?;
    fs::rename(&tmp, dir.join(JOURNAL))?;
    sync_dir(dir)
}

/// Checkpoint a closed database's WAL into its main file, so it can be moved alone.
fn fold_wal(path: &Path) -> Result<(), ExportError> {
    let db = Database::open_no_migrate(path)?;
    db.conn
        .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        .map_err(toku_db::DbError::from)?;
    drop(db);
    if SIDECARS
        .iter()
        .any(|suffix| with_suffix(path, suffix).exists())
    {
        return Err(ExportError::Other(format!(
            "{} is still open; close it before restoring",
            path.display()
        )));
    }
    Ok(())
}

/// Move a self-contained database file (see [`fold_wal`]). Sidecars at the destination are
/// removed first so stale ones can't be applied to the moved file.
fn move_database(from: &Path, to: &Path) -> Result<(), ExportError> {
    for suffix in SIDECARS {
        remove_if_exists(&with_suffix(to, suffix))?;
    }
    if from.exists() {
        fs::rename(from, to)?;
    }
    Ok(())
}

fn remove_database(path: &Path) -> Result<(), ExportError> {
    remove_if_exists(path)?;
    for suffix in SIDECARS {
        remove_if_exists(&with_suffix(path, suffix))?;
    }
    Ok(())
}

fn remove_if_exists(path: &Path) -> Result<(), ExportError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

fn parent(library_path: &Path) -> Result<&Path, ExportError> {
    library_path
        .parent()
        .ok_or_else(|| ExportError::Other("the library path has no folder".into()))
}

fn file_name(path: &Path) -> Result<String, ExportError> {
    path.file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .ok_or_else(|| ExportError::Other(format!("{} has no file name", path.display())))
}

/// Make renames in `dir` durable.
fn sync_dir(dir: &Path) -> Result<(), ExportError> {
    #[cfg(unix)]
    fs::File::open(dir)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = dir;
    Ok(())
}
