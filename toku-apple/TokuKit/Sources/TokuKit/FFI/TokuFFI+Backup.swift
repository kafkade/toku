import Foundation
import CTokuFFI

/// Entity counts of a backup's library (deleted books included, as tombstones).
public struct BackupCounts: Codable, Equatable, Sendable {
    public let books: Int
    public let readingSessions: Int
    public let readingProgress: Int
    public let tags: Int
    public let shelves: Int
}

/// What a backup file is, before it is decrypted (`counts` are as the file states them;
/// staging verifies them).
public struct BackupInfo: Decodable, Equatable, Sendable {
    public enum Encryption: String, Decodable, Sendable {
        /// Not encrypted (made by the toku command-line tool without `--encrypt`).
        case none
        /// Encrypted with a passphrase (backups made in the app).
        case passphrase
        /// Encrypted with a sync key by the command-line tool; not restorable in the app.
        case syncKey = "sync_key"
    }

    public let formatVersion: Int
    public let createdAt: String
    public let encryption: Encryption
    public let counts: BackupCounts
}

/// A backup written by `TokuFFI.writeBackup`.
public struct BackupSummary: Decodable, Equatable, Sendable {
    public let counts: BackupCounts
    public let encrypted: Bool
    /// Ebook files whose contents aren't in the (encrypted) backup.
    public let filesOmitted: Int
}

/// A backup restored into a staged library beside the open one and verified, ready to install.
public struct StagedRestore: Decodable, Equatable, Sendable {
    public let stagedPath: String
    public let createdAt: String
    public let encrypted: Bool
    /// What the restored library holds (verified against the backup).
    public let counts: BackupCounts
}

/// What `TokuFFI.recoverRestore` found at launch.
public enum RestoreRecovery: String, Decodable, Sendable {
    /// No restore was in progress.
    case none
    /// An interrupted restore was undone; the previous library is back.
    case rolledBack = "rolled_back"
    /// The restored library is in place: open it, then call `commitRestore`.
    case installed
}

/// A key derived from a backup passphrase (Argon2id). Deriving takes about a second and 64 MB:
/// do it off the main thread and without holding the library.
public final class BackupKey: @unchecked Sendable {
    let pointer: OpaquePointer

    init(_ pointer: OpaquePointer) {
        self.pointer = pointer
    }

    deinit {
        toku_backup_key_free(pointer)
    }
}

/// Library export formats (open formats for spreadsheets and other apps).
public enum ExportFormat: String, CaseIterable, Identifiable, Sendable {
    case json, csv

    public var id: String { rawValue }
    public var fileExtension: String { rawValue }
    public var title: String { self == .json ? "JSON" : "CSV" }
}

extension TokuFFI {
    // MARK: - Backup and restore without the open library (any thread)

    /// A new key for a backup, from `passphrase` and a fresh salt.
    public static func newBackupKey(passphrase: String) throws -> BackupKey {
        var out: OpaquePointer?
        try check(passphrase.withCString { toku_backup_key_new($0, &out) })
        guard let out else { throw TokuError.nullPointer }
        return BackupKey(out)
    }

    /// The key of the passphrase-encrypted backup at `url`. A wrong passphrase is only
    /// detected by `stageRestore`.
    public static func backupKey(for url: URL, passphrase: String) throws -> BackupKey {
        var out: OpaquePointer?
        try check(
            url.path.withCString { p in
                passphrase.withCString { toku_backup_key_for(p, $0, &out) }
            })
        guard let out else { throw TokuError.nullPointer }
        return BackupKey(out)
    }

    /// Describe the backup at `url` without decrypting it.
    public static func inspectBackup(at url: URL) throws -> BackupInfo {
        try json(BackupInfo.self) { out in url.path.withCString { toku_backup_inspect($0, out) } }
    }

    /// Decrypt the backup at `url` (with `key`, or nil when it isn't encrypted) into a new
    /// library beside `libraryPath` and verify it. The library itself isn't touched, so this
    /// can run while it is open. Throws `TokuError.wrongKey` for a wrong passphrase.
    public static func stageRestore(
        from url: URL, key: BackupKey?, libraryPath: String
    ) throws -> StagedRestore {
        try json(StagedRestore.self) { out in
            url.path.withCString { b in
                libraryPath.withCString { toku_restore_stage(b, key?.pointer, $0, out) }
            }
        }
    }

    /// Put the staged library in place of `libraryPath`, which must be closed. On failure the
    /// library is put back. Then open it and call `commitRestore` (or `rollbackRestore`).
    public static func installRestore(libraryPath: String) throws {
        try check(libraryPath.withCString { toku_restore_install($0) })
    }

    /// Finish an installed restore (deletes the previous library and sync credentials).
    public static func commitRestore(libraryPath: String) throws {
        try check(libraryPath.withCString { toku_restore_commit($0) })
    }

    /// Delete a staged restore that won't be installed.
    public static func discardRestore(libraryPath: String) throws {
        try check(libraryPath.withCString { toku_restore_discard($0) })
    }

    /// Undo an installed or interrupted restore; the library must be closed.
    public static func rollbackRestore(libraryPath: String) throws {
        try check(libraryPath.withCString { toku_restore_rollback($0) })
    }

    /// At launch, before opening the library: finish or undo an interrupted restore.
    public static func recoverRestore(libraryPath: String) throws -> RestoreRecovery {
        try json(RestoreRecovery.self) { out in
            libraryPath.withCString { toku_restore_recover($0, out) }
        }
    }

    // MARK: - With the open library

    /// Write an encrypted backup of the library to `url`, sealed with `key`.
    public func writeBackup(to url: URL, key: BackupKey) throws -> BackupSummary {
        try perform {
            try TokuFFI.json(BackupSummary.self) { out in
                url.path.withCString { toku_backup_write(db, key.pointer, $0, out) }
            }
        }
    }

    /// Export the library to `url` as JSON or CSV.
    public func exportLibrary(as format: ExportFormat, to url: URL) throws {
        try perform {
            try TokuFFI.check(
                format.rawValue.withCString { f in
                    url.path.withCString { toku_export_library(db, f, $0) }
                })
        }
    }

    /// Call `body` with an out-pointer for JSON and decode the result.
    private static func json<T: Decodable>(
        _ type: T.Type,
        _ body: (UnsafeMutablePointer<UnsafeMutablePointer<CChar>?>) -> TokuStatus
    ) throws -> T {
        var out: UnsafeMutablePointer<CChar>?
        try check(body(&out))
        defer { toku_free_string(out) }
        guard let out else { throw TokuError.nullPointer }
        return try JSONDecoder.toku.decode(T.self, from: Data(String(cString: out).utf8))
    }
}
