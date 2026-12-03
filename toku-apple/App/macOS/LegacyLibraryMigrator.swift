import AppKit
import Foundation
import TokuKit

/// Moves the library of the earlier, unsandboxed Mac beta
/// (`~/Library/Application Support/dev.toku.app/library.db`) into this app's container (R-14).
///
/// Guarantees:
/// - The source is only **read**: SQLite never opens it, nothing is created, changed, or removed
///   there. Its files are copied while the earlier app is not running, and the copy is kept only
///   if no source file changed during the copy.
/// - The copy is compacted and verified (toku schema, integrity, row counts of every library
///   table, foreign keys) before it replaces anything.
/// - Only an absent or empty library is ever replaced; an empty one is kept in a
///   `pre-migration-…` folder. Each step is recorded in a journal so an interrupted migration is
///   finished or rolled back on the next launch. Nothing ever opens an empty library silently.
///
/// Not migrated: the earlier app's relay-sync settings and credentials (the relay is dormant).
/// The earlier app had no cover cache.
struct LegacyLibraryMigrator {
    /// Bundle ID of the earlier Mac beta.
    static let earlierAppBundleID = "com.kafkade.toku.mac"

    let dataDirectory: URL
    /// Whether the earlier app is running (injectable for tests).
    var isEarlierAppRunning: () -> Bool = {
        !NSRunningApplication.runningApplications(
            withBundleIdentifier: LegacyLibraryMigrator.earlierAppBundleID
        ).isEmpty
    }
    /// Test hook: runs between copying the source files and re-checking them.
    var afterSourceCopy: (() throws -> Void)?
    /// Test hook: simulate a crash at a step (throws `SimulatedInterruption`).
    var interruptAt: InterruptionPoint?

    enum InterruptionPoint { case afterBackup, afterInstall }
    struct SimulatedInterruption: Error {}

    /// The earlier app's library folder in the real home folder (in the sandbox,
    /// `FileManager`'s home is the container).
    static func defaultLegacyFolder() -> URL {
        let home: String
        if let pw = getpwuid(getuid()), let dir = pw.pointee.pw_dir {
            home = String(cString: dir)
        } else {
            home = NSHomeDirectory()
        }
        return URL(fileURLWithPath: home, isDirectory: true)
            .appendingPathComponent("Library/Application Support/dev.toku.app", isDirectory: true)
    }

    // MARK: - Files

    var libraryURL: URL { dataDirectory.appendingPathComponent("library.db") }
    var markerURL: URL { dataDirectory.appendingPathComponent("legacy-migration.json") }
    var journalURL: URL { dataDirectory.appendingPathComponent(".legacy-migration-pending.json") }
    var stagingURL: URL {
        dataDirectory.appendingPathComponent(".legacy-migration-staging", isDirectory: true)
    }
    var stagedLibraryURL: URL { stagingURL.appendingPathComponent("library.db") }

    // MARK: - Marker

    struct Marker: Codable, Equatable {
        enum Outcome: String, Codable { case migrated, declined }
        var outcome: Outcome
        var date: Date
        var source: String?
        var counts: [String: Int]?
    }

    func readMarker() -> Marker? {
        guard let data = try? Data(contentsOf: markerURL) else { return nil }
        return try? Self.decoder.decode(Marker.self, from: data)
    }

    func writeMarker(_ marker: Marker) throws {
        try Self.encoder.encode(marker).write(to: markerURL, options: .atomic)
    }

    func removeMarker() throws {
        if FileManager.default.fileExists(atPath: markerURL.path) {
            try FileManager.default.removeItem(at: markerURL)
        }
    }

    // MARK: - Launch decision

    enum LaunchDecision: Equatable {
        /// Open the existing library (no create).
        case openExisting
        /// Ask: bring the earlier library, or start empty. `reason` explains an unusual state.
        case choose(reason: String?)
    }

    /// What to do at launch, after `resolvePendingMigration()`. Never creates or opens a library.
    func launchDecision() -> LaunchDecision {
        let marker = readMarker()
        guard FileManager.default.fileExists(atPath: libraryURL.path) else {
            if marker != nil {
                return .choose(reason: """
                    Your library file is missing from \(dataDirectory.path). \
                    Nothing was created or deleted.
                    """)
            }
            return .choose(reason: nil)
        }
        if marker != nil { return .openExisting }
        // No decision yet: an empty library (for example from an earlier test build) still
        // gets the choice; a library with data opens normally.
        guard let inspection = try? TokuFFI.inspectLibrary(atPath: libraryURL.path) else {
            return .openExisting  // Let the open report what is wrong.
        }
        return inspection.hasUserData ? .openExisting : .choose(reason: nil)
    }

    // MARK: - Migration

    struct Report: Codable, Equatable {
        var source: String
        var counts: [String: Int]
    }

    enum MigrationError: LocalizedError, Equatable {
        case earlierAppRunning
        case noLibrary(String)
        case notClosedCleanly
        case changedWhileCopying
        case notATokuLibrary
        case damaged(String)
        case unsupportedVersion(Int?, current: Int)
        case verificationFailed(String)
        case destinationNotEmpty
        case interruptedMigrationNeedsAttention(String)
        case alreadyInProgress

        var errorDescription: String? {
            switch self {
            case .earlierAppRunning:
                return "The earlier toku app is running. Quit it, then try again."
            case .noLibrary(let folder):
                return "There is no toku library (library.db) in \(folder). Choose the folder that contains it."
            case .notClosedCleanly:
                return "The earlier library wasn't closed cleanly. Open the earlier toku app once, quit it, then try again."
            case .changedWhileCopying:
                return "The earlier library changed while it was being copied. Make sure the earlier toku app is closed, then try again."
            case .notATokuLibrary:
                return "That file isn't a toku library."
            case .damaged(let detail):
                return "The earlier library is damaged, so it wasn't moved (\(detail))."
            case .unsupportedVersion(let version, let current):
                let found = version.map(String.init) ?? "unknown"
                return "The earlier library uses schema version \(found); this app can move versions 10 to \(current)."
            case .verificationFailed(let detail):
                return "The copied library didn't match the original, so nothing was replaced (\(detail))."
            case .destinationNotEmpty:
                return "This app already has a library with data. Moving the earlier library only fills an empty library."
            case .interruptedMigrationNeedsAttention(let detail):
                return "toku couldn't finish moving your library. Nothing was deleted (\(detail))."
            case .alreadyInProgress:
                return "The library is already being moved. Wait for it to finish."
            }
        }
    }

    /// Copy, verify, and install the library in `sourceFolder`. The app must not have the
    /// destination library open. On success the library is installed but not yet committed:
    /// open it, then call `commit(_:)`.
    func migrate(from sourceFolder: URL) throws -> Report {
        try migrate(from: sourceFolder, holding: acquireLock())
    }

    /// `migrate(from:)` for a caller that already holds the data-directory lock (and keeps it
    /// through opening and committing the installed library).
    func migrate(from sourceFolder: URL, holding _: MigrationLock) throws -> Report {
        let fm = FileManager.default
        guard !fm.fileExists(atPath: journalURL.path) else {
            throw MigrationError.interruptedMigrationNeedsAttention(
                "an earlier attempt hasn't finished; quit and reopen toku to finish or undo it")
        }
        let names = ["library.db", "library.db-wal", "library.db-shm"]
        let sources = names.map { sourceFolder.appendingPathComponent($0) }

        if isEarlierAppRunning() { throw MigrationError.earlierAppRunning }
        let before = try sources.map(FileState.init(at:))
        guard before[0].exists else { throw MigrationError.noLibrary(sourceFolder.path) }
        if before[1].exists != before[2].exists { throw MigrationError.notClosedCleanly }

        try removeStaging()
        try fm.createDirectory(at: stagingURL, withIntermediateDirectories: true)
        defer { if !fm.fileExists(atPath: journalURL.path) { try? removeStaging() } }

        // Copy the main file and WAL; the -shm index is rebuilt from the WAL.
        let sourceCopy = stagingURL.appendingPathComponent("source.db")
        try fm.copyItem(at: sources[0], to: sourceCopy)
        if before[1].exists {
            try fm.copyItem(at: sources[1], to: stagingURL.appendingPathComponent("source.db-wal"))
        }
        try afterSourceCopy?()
        let after = try sources.map(FileState.init(at:))
        if isEarlierAppRunning() || after != before { throw MigrationError.changedWhileCopying }

        // Snapshot and check the private copy.
        try TokuFFI.compactCopy(fromPath: sourceCopy.path, toPath: stagedLibraryURL.path)
        let original = try TokuFFI.inspectLibrary(atPath: stagedLibraryURL.path)
        guard original.isTokuLibrary else { throw MigrationError.notATokuLibrary }
        guard original.integrityProblems.isEmpty else {
            throw MigrationError.damaged(original.integrityProblems.prefix(3).joined(separator: "; "))
        }
        guard let version = original.schemaVersion, version >= 10,
            version <= original.currentSchemaVersion
        else {
            throw MigrationError.unsupportedVersion(
                original.schemaVersion, current: original.currentSchemaVersion)
        }

        // Upgrade the copy to this app's schema and verify nothing was lost.
        try TokuFFI(existingPath: stagedLibraryURL.path).close()
        try TokuFFI.normalizeLibrary(atPath: stagedLibraryURL.path)
        let upgraded = try TokuFFI.inspectLibrary(atPath: stagedLibraryURL.path)
        try Self.verify(upgraded, matches: original)

        // Only an absent or empty library may be replaced; keep an empty one aside.
        if fm.fileExists(atPath: libraryURL.path) {
            let existing = try TokuFFI.inspectLibrary(atPath: libraryURL.path)
            guard !existing.hasUserData else { throw MigrationError.destinationNotEmpty }
            try TokuFFI.normalizeLibrary(atPath: libraryURL.path)
        }
        // Anything at the destination (an empty library, or leftover -wal/-shm files that
        // SQLite would otherwise replay into the installed library) is set aside, never deleted.
        let destinationFiles = [libraryURL] + Self.sidecars(of: libraryURL)
        let backupFolder: URL? =
            destinationFiles.contains { fm.fileExists(atPath: $0.path) }
            ? dataDirectory.appendingPathComponent(
                "pre-migration-\(Self.timestamp())", isDirectory: true)
            : nil

        let staged = try FileState(at: stagedLibraryURL)
        let journal = Journal(
            source: sourceFolder.path, stagedInode: staged.inode, stagedSize: staged.size,
            backupFolder: backupFolder?.path, counts: upgraded.counts)
        try Self.encoder.encode(journal).write(to: journalURL, options: .atomic)

        do {
            try install(backupFolder: backupFolder)
        } catch is SimulatedInterruption {
            throw SimulatedInterruption()
        } catch {
            _ = try? resolvePendingLocked()
            throw error
        }
        // The same check recovery uses: the installed file is the verified copy.
        try verifyInstalled(journal)
        var verified = journal
        verified.installedVerified = true
        try Self.encoder.encode(verified).write(to: journalURL, options: .atomic)
        return Report(source: journal.source, counts: journal.counts)
    }

    private func install(backupFolder: URL?) throws {
        let fm = FileManager.default
        if let backupFolder {
            try fm.createDirectory(at: backupFolder, withIntermediateDirectories: true)
            // Sidecars first: the main file was normalized, so it stands alone until moved.
            for url in Self.sidecars(of: libraryURL) + [libraryURL]
            where fm.fileExists(atPath: url.path) {
                try fm.moveItem(
                    at: url, to: backupFolder.appendingPathComponent(url.lastPathComponent))
            }
        }
        if interruptAt == .afterBackup { throw SimulatedInterruption() }
        try fm.moveItem(at: stagedLibraryURL, to: libraryURL)
        if interruptAt == .afterInstall { throw SimulatedInterruption() }
    }

    /// Test hooks: make `commit` fail at the marker or at removing the journal.
    var failCommit = false
    var failJournalRemoval = false

    /// Record a migration as finished once the installed library opened (before the app shows
    /// it, so nothing has been edited yet).
    func commit(_ report: Report) throws {
        if failCommit { throw CocoaError(.fileWriteNoPermission) }
        try writeMarker(
            Marker(outcome: .migrated, date: Date(), source: report.source, counts: report.counts))
        if failJournalRemoval { throw CocoaError(.fileWriteNoPermission) }
        // Must succeed before the library is shown: a leftover journal would make the next
        // launch re-verify a library the user has since edited.
        if FileManager.default.fileExists(atPath: journalURL.path) {
            try FileManager.default.removeItem(at: journalURL)
        }
        try? removeStaging()
    }

    // MARK: - Recovery

    enum PendingResolution: Equatable {
        case none
        /// The library was installed; open it with `TokuFFI(existingPath:)` and `commit` before
        /// showing it.
        case installed(Report)
        /// The interrupted migration was undone; decide again.
        case rolledBack
    }

    /// Finish or undo an interrupted migration. Call at launch before deciding what to open.
    /// Throws `interruptedMigrationNeedsAttention` (keeping the journal, backup, and staging)
    /// when it can't prove either outcome.
    func resolvePendingMigration(holding _: MigrationLock) throws -> PendingResolution {
        try resolvePendingLocked()
    }

    private func resolvePendingLocked() throws -> PendingResolution {
        let fm = FileManager.default
        guard fm.fileExists(atPath: journalURL.path) else {
            try? removeStaging()
            return .none
        }
        let journal: Journal
        do {
            journal = try Self.decoder.decode(Journal.self, from: Data(contentsOf: journalURL))
        } catch {
            // Keep the journal, staging, and backup for a later attempt or by hand.
            throw MigrationError.interruptedMigrationNeedsAttention(
                "the migration journal can't be read")
        }

        let savedLibrary = journal.backupFolder.map {
            URL(fileURLWithPath: $0).appendingPathComponent("library.db")
        }
        let backupHolds = savedLibrary.map { fm.fileExists(atPath: $0.path) } ?? false

        if fm.fileExists(atPath: libraryURL.path) {
            let installed = try FileState(at: libraryURL)
            if journal.installedVerified == true, installed.inode == journal.stagedInode {
                // Verified and possibly opened (WAL files) before a crash, never shown to the
                // user: fold any WAL back in, then re-check integrity and counts.
                do {
                    try TokuFFI.normalizeLibrary(atPath: libraryURL.path)
                    let inspection = try TokuFFI.inspectLibrary(atPath: libraryURL.path)
                    guard inspection.integrityProblems.isEmpty, inspection.counts == journal.counts
                    else { throw MigrationError.verificationFailed("counts changed") }
                } catch {
                    throw MigrationError.interruptedMigrationNeedsAttention(
                        "the installed library didn't verify")
                }
                return .installed(Report(source: journal.source, counts: journal.counts))
            }
            guard installed.inode == journal.stagedInode, installed.size == journal.stagedSize
            else {
                // The install never happened. If nothing was set aside either, the library in
                // place is the original: drop the attempt.
                if backupHolds {
                    throw MigrationError.interruptedMigrationNeedsAttention(
                        "an unexpected library file is in place")
                }
                try? fm.removeItem(at: journalURL)
                try? removeStaging()
                return .rolledBack
            }
            try verifyInstalled(journal)
            // Record the verified phase before the caller opens it (opening adds WAL files).
            var verified = journal
            verified.installedVerified = true
            try Self.encoder.encode(verified).write(to: journalURL, options: .atomic)
            return .installed(Report(source: journal.source, counts: journal.counts))
        }

        // Not installed: put the earlier empty library back, if one was set aside.
        if let saved = savedLibrary, backupHolds {
            do {
                try fm.moveItem(at: saved, to: libraryURL)
            } catch {
                throw MigrationError.interruptedMigrationNeedsAttention(
                    "couldn't restore \(saved.path)")
            }
            let folder = saved.deletingLastPathComponent()
            if (try? fm.contentsOfDirectory(atPath: folder.path))?.isEmpty == true {
                try? fm.removeItem(at: folder)
            }
        }
        try? fm.removeItem(at: journalURL)
        try? removeStaging()
        return .rolledBack
    }

    /// The installed library is the verified staged file, intact, with the expected counts.
    private func verifyInstalled(_ journal: Journal) throws {
        let fail = { (detail: String) in
            MigrationError.interruptedMigrationNeedsAttention(detail)
        }
        guard Self.sidecars(of: libraryURL).allSatisfy({
            !FileManager.default.fileExists(atPath: $0.path)
        }) else { throw fail("unexpected -wal/-shm files next to the installed library") }
        guard let installed = try? FileState(at: libraryURL), installed.exists,
            installed.inode == journal.stagedInode, installed.size == journal.stagedSize
        else { throw fail("the installed library isn't the verified copy") }
        guard let inspection = try? TokuFFI.inspectLibrary(atPath: libraryURL.path),
            inspection.integrityProblems.isEmpty, inspection.counts == journal.counts
        else { throw fail("the installed library didn't verify") }
    }

    /// An exclusive lock on the data directory, held while anything resolves, migrates,
    /// creates, or first opens the library, so two windows or two app instances never do it at
    /// the same time. Released when the value is deallocated.
    final class MigrationLock: @unchecked Sendable {
        fileprivate let fd: Int32
        fileprivate init(fd: Int32) { self.fd = fd }
        deinit {
            flock(fd, LOCK_UN)
            close(fd)
        }
    }

    func acquireLock() throws -> MigrationLock {
        let lockPath = dataDirectory.appendingPathComponent(".legacy-migration.lock").path
        let fd = open(lockPath, O_CREAT | O_RDWR, 0o600)
        guard fd >= 0 else {
            throw MigrationError.interruptedMigrationNeedsAttention("can't create the lock file")
        }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            throw MigrationError.alreadyInProgress
        }
        return MigrationLock(fd: fd)
    }

    static func sidecars(of library: URL) -> [URL] {
        ["-wal", "-shm"].map { URL(fileURLWithPath: library.path + $0) }
    }

    // MARK: - Helpers

    struct Journal: Codable {
        var source: String
        var stagedInode: UInt64
        var stagedSize: UInt64
        var backupFolder: String?
        var counts: [String: Int]
        /// Set once the installed file passed verification (it may have been opened since).
        var installedVerified: Bool?
    }

    /// Presence and identity of a file; equal states mean no write happened in between.
    struct FileState: Equatable {
        var exists: Bool
        var size: UInt64 = 0
        var modified: Date?
        var inode: UInt64 = 0

        init(at url: URL) throws {
            guard FileManager.default.fileExists(atPath: url.path) else {
                exists = false
                return
            }
            let attrs = try FileManager.default.attributesOfItem(atPath: url.path)
            exists = true
            size = (attrs[.size] as? NSNumber)?.uint64Value ?? 0
            modified = attrs[.modificationDate] as? Date
            inode = (attrs[.systemFileNumber] as? NSNumber)?.uint64Value ?? 0
        }
    }

    static func verify(_ upgraded: LibraryInspection, matches original: LibraryInspection) throws {
        guard upgraded.integrityProblems.isEmpty else {
            throw MigrationError.verificationFailed("integrity check failed after upgrade")
        }
        guard upgraded.schemaVersion == upgraded.currentSchemaVersion else {
            throw MigrationError.verificationFailed("schema upgrade incomplete")
        }
        for (table, count) in original.counts where upgraded.counts[table] != count {
            throw MigrationError.verificationFailed(
                "\(table): \(count) before, \(upgraded.counts[table] ?? 0) after")
        }
        guard upgraded.foreignKeyViolations <= original.foreignKeyViolations else {
            throw MigrationError.verificationFailed("new broken references after upgrade")
        }
    }

    private func removeStaging() throws {
        if FileManager.default.fileExists(atPath: stagingURL.path) {
            try FileManager.default.removeItem(at: stagingURL)
        }
    }

    private static func timestamp() -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyyMMdd-HHmmss"
        return f.string(from: Date())
    }

    private static let encoder: JSONEncoder = {
        let e = JSONEncoder()
        e.dateEncodingStrategy = .iso8601
        e.outputFormatting = [.prettyPrinted, .sortedKeys]
        return e
    }()

    private static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.dateDecodingStrategy = .iso8601
        return d
    }()
}
