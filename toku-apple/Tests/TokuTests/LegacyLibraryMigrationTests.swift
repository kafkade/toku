#if os(macOS)
import CryptoKit
import Foundation
import TokuKit
import XCTest
@testable import Toku

/// Moving the earlier Mac beta's library into the app (R-14), against fixture folders.
@MainActor
final class LegacyLibraryMigrationTests: XCTestCase {
    private var root: URL!
    private var legacy: URL!
    private var data: URL!

    override func setUp() async throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("toku-migration-\(UUID().uuidString)", isDirectory: true)
        legacy = root.appendingPathComponent("dev.toku.app", isDirectory: true)
        data = root.appendingPathComponent("com.kafkade.toku", isDirectory: true)
        try FileManager.default.createDirectory(at: legacy, withIntermediateDirectories: true)
        try FileManager.default.createDirectory(at: data, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: root)
    }

    // MARK: - Fixtures

    private var legacyDB: URL { legacy.appendingPathComponent("library.db") }
    private var library: URL { data.appendingPathComponent("library.db") }

    private func migrator() -> LegacyLibraryMigrator {
        var m = LegacyLibraryMigrator(dataDirectory: data)
        m.isEarlierAppRunning = { false }
        return m
    }

    private func launch() -> AppState {
        AppState(dataDirectory: data, legacyMigration: .offer(legacyFolder: legacy))
    }

    /// A beta library with `count` books. Returns the still-open handle so the rows stay in
    /// the WAL, as the beta leaves them (it closes only in `deinit`).
    @discardableResult
    private func makeLegacyLibrary(books count: Int) throws -> TokuFFI {
        let ffi = try TokuFFI(path: legacyDB.path)
        for i in 0..<count {
            _ = try ffi.addBook(title: "Beta book \(i)", author: "Author \(i)")
        }
        return ffi
    }

    /// Bytes of every file in the folder (to prove the source is untouched).
    private func snapshot(_ folder: URL) throws -> [String: String] {
        var result: [String: String] = [:]
        for name in try FileManager.default.contentsOfDirectory(atPath: folder.path) {
            let bytes = try Data(contentsOf: folder.appendingPathComponent(name))
            result[name] = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
        }
        return result
    }

    private func exists(_ url: URL) -> Bool { FileManager.default.fileExists(atPath: url.path) }

    // MARK: - Success

    func testMigratesALiveWALLibraryAndLeavesTheSourceUntouched() async throws {
        let beta = try makeLegacyLibrary(books: 3)
        XCTAssertTrue(exists(legacy.appendingPathComponent("library.db-wal")))
        let before = try snapshot(legacy)

        let state = launch()
        XCTAssertEqual(state.launchState, .chooseLegacyMigration(reason: nil))
        XCTAssertFalse(exists(library), "the choice screen must not create a library")

        let report = try await state.migrateLegacyLibrary(from: legacy, using: migrator())
        XCTAssertEqual(report.counts["books"], 3)
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertNil(state.errorMessage)
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().count, 3)
        XCTAssertEqual(try snapshot(legacy), before, "source files must be unchanged")
        XCTAssertEqual(migrator().readMarker()?.outcome, .migrated)
        XCTAssertFalse(exists(migrator().stagingURL))
        XCTAssertFalse(exists(migrator().journalURL))
        beta.close()

        // Relaunch opens the migrated library without asking again.
        state.ffi?.close()
        let relaunched = launch()
        XCTAssertEqual(relaunched.launchState, .ready)
        XCTAssertEqual(try XCTUnwrap(relaunched.ffi).listBooks().count, 3)
    }

    func testAnEmptyLibraryInTheAppIsKeptAsideNotDeleted() async throws {
        try makeLegacyLibrary(books: 2).close()
        let empty = launch()
        empty.startWithEmptyLibrary()
        XCTAssertTrue(exists(library))
        empty.returnToLegacyMigrationChoice()
        XCTAssertEqual(empty.launchState, .chooseLegacyMigration(reason: nil))
        XCTAssertNil(migrator().readMarker(), "the decline is withdrawn")

        _ = try await empty.migrateLegacyLibrary(from: legacy, using: migrator())
        XCTAssertEqual(try XCTUnwrap(empty.ffi).listBooks().count, 2)
        let kept = try FileManager.default.contentsOfDirectory(atPath: data.path)
            .filter { $0.hasPrefix("pre-migration-") }
        XCTAssertEqual(kept.count, 1)
        XCTAssertTrue(exists(data.appendingPathComponent(kept[0]).appendingPathComponent("library.db")))
    }

    func testTheEarlierLibraryWaitsWhileABookIsBeingAdded() throws {
        let app = launch()
        app.startWithEmptyLibrary()
        let screen = UUID()
        app.beginAddFlow(screen)
        app.beginAddFlow(screen)  // A repeated appearance counts once.
        app.returnToLegacyMigrationChoice()
        XCTAssertEqual(app.launchState, .ready, "an add may still be saved")
        XCTAssertEqual(app.legacyMigrationNotice, "Finish adding the book first.")
        XCTAssertNotNil(app.ffi)

        // The screen closed, but its save is still running.
        let finishSave = app.beginAddSave()
        app.endAddFlow(screen)
        app.legacyMigrationNotice = nil
        app.returnToLegacyMigrationChoice()
        XCTAssertEqual(app.launchState, .ready)
        XCTAssertNotNil(app.legacyMigrationNotice)

        finishSave()
        finishSave()  // Idempotent.
        app.legacyMigrationNotice = nil
        app.returnToLegacyMigrationChoice()
        XCTAssertEqual(app.launchState, .chooseLegacyMigration(reason: nil))
    }

    func testAddScreensReportTheirSavesToAppState() async throws {
        let app = launch()
        app.startWithEmptyLibrary()
        let vm = try XCTUnwrap(app.makeAddBookViewModel(mode: .manual))
        vm.draft.title = "Saved"
        vm.saveDraft()
        XCTAssertTrue(app.isAddingBook, "held from before the save starts")
        let deadline = Date().addingTimeInterval(5)
        while app.isAddingBook && Date() < deadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertFalse(app.isAddingBook)
        XCTAssertEqual(try XCTUnwrap(app.ffi).listBooks().map(\.title), ["Saved"])
    }

    // MARK: - Refusals (nothing changes)

    func testRefusesWhileTheEarlierAppRuns() throws {
        try makeLegacyLibrary(books: 1).close()
        var m = migrator()
        m.isEarlierAppRunning = { true }
        XCTAssertThrowsError(try m.migrate(from: legacy)) {
            XCTAssertEqual($0 as? LegacyLibraryMigrator.MigrationError, .earlierAppRunning)
        }
        XCTAssertFalse(exists(library))
        XCTAssertFalse(exists(m.stagingURL))
    }

    func testRefusesAFolderWithoutALibrary() {
        XCTAssertThrowsError(try migrator().migrate(from: legacy)) {
            XCTAssertEqual(
                $0 as? LegacyLibraryMigrator.MigrationError, .noLibrary(self.legacy.path))
        }
    }

    func testRefusesAWALWithoutItsIndex() throws {
        let beta = try makeLegacyLibrary(books: 1)
        let copy = root.appendingPathComponent("unclean", isDirectory: true)
        try FileManager.default.createDirectory(at: copy, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: legacyDB, to: copy.appendingPathComponent("library.db"))
        try FileManager.default.copyItem(
            at: legacy.appendingPathComponent("library.db-wal"),
            to: copy.appendingPathComponent("library.db-wal"))
        beta.close()
        XCTAssertThrowsError(try migrator().migrate(from: copy)) {
            XCTAssertEqual($0 as? LegacyLibraryMigrator.MigrationError, .notClosedCleanly)
        }
        XCTAssertFalse(exists(library))
    }

    func testDiscardsACopyTakenWhileTheSourceChanged() throws {
        let beta = try makeLegacyLibrary(books: 1)
        var m = migrator()
        m.afterSourceCopy = { _ = try beta.addBook(title: "Written during the copy") }
        XCTAssertThrowsError(try m.migrate(from: legacy)) {
            XCTAssertEqual($0 as? LegacyLibraryMigrator.MigrationError, .changedWhileCopying)
        }
        XCTAssertFalse(exists(library))
        XCTAssertFalse(exists(m.stagingURL))
        beta.close()
    }

    func testRefusesADamagedLibraryAndLeavesItAlone() throws {
        try Data(repeating: 0x42, count: 16384).write(to: legacyDB)
        let before = try snapshot(legacy)
        XCTAssertThrowsError(try migrator().migrate(from: legacy))
        XCTAssertEqual(try snapshot(legacy), before)
        XCTAssertFalse(exists(library))

        let state = launch()
        XCTAssertEqual(state.launchState, .chooseLegacyMigration(reason: nil))
        XCTAssertFalse(exists(library), "a failed migration never opens an empty library")
    }

    func testNeverReplacesALibraryWithData() throws {
        try makeLegacyLibrary(books: 1).close()
        let existing = try TokuFFI(path: library.path)
        _ = try existing.addBook(title: "Already here")
        existing.close()
        XCTAssertThrowsError(try migrator().migrate(from: legacy)) {
            XCTAssertEqual($0 as? LegacyLibraryMigrator.MigrationError, .destinationNotEmpty)
        }
        let reopened = try TokuFFI(existingPath: library.path)
        XCTAssertEqual(try reopened.listBooks().map(\.title), ["Already here"])
    }

    // MARK: - Interruptions

    func testInterruptionBeforeInstallRollsBackOnLaunch() throws {
        try makeLegacyLibrary(books: 2).close()
        try TokuFFI(path: library.path).close()  // An empty library from an earlier test build.
        var m = migrator()
        m.interruptAt = .afterBackup
        XCTAssertThrowsError(try m.migrate(from: legacy))
        XCTAssertFalse(exists(library))

        let state = launch()
        XCTAssertEqual(state.launchState, .chooseLegacyMigration(reason: nil))
        XCTAssertTrue(exists(library), "the empty library is put back")
        XCTAssertFalse(exists(m.journalURL))
        XCTAssertNil(state.ffi)
    }

    func testInterruptionAfterInstallFinishesOnLaunch() throws {
        try makeLegacyLibrary(books: 2).close()
        var m = migrator()
        m.interruptAt = .afterInstall
        XCTAssertThrowsError(try m.migrate(from: legacy))
        XCTAssertNil(m.readMarker())

        let state = launch()
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().count, 2)
        XCTAssertEqual(m.readMarker()?.outcome, .migrated)
        XCTAssertFalse(exists(m.journalURL))
    }

    func testAnInstalledLibraryThatVanishedIsNotRecreated() throws {
        try makeLegacyLibrary(books: 2).close()
        var m = migrator()
        m.interruptAt = .afterInstall
        XCTAssertThrowsError(try m.migrate(from: legacy))
        try FileManager.default.removeItem(at: library)

        let state = launch()
        XCTAssertEqual(state.launchState, .chooseLegacyMigration(reason: nil))
        XCTAssertFalse(exists(library))
        XCTAssertNil(m.readMarker())
    }

    func testAnUnexpectedFileAfterAnInterruptionKeepsEverything() throws {
        try makeLegacyLibrary(books: 2).close()
        try TokuFFI(path: library.path).close()
        var m = migrator()
        m.interruptAt = .afterBackup
        XCTAssertThrowsError(try m.migrate(from: legacy))
        try TokuFFI(path: library.path).close()  // Something else put a library in place.

        let state = launch()
        XCTAssertNil(state.ffi)
        XCTAssertNotNil(state.errorMessage)
        XCTAssertTrue(exists(m.journalURL), "the journal and backup are kept for recovery")
    }

    func testAnUnreadableJournalKeepsEverythingAndOpensNothing() throws {
        try makeLegacyLibrary(books: 1).close()
        var m = migrator()
        m.interruptAt = .afterBackup
        try TokuFFI(path: library.path).close()
        XCTAssertThrowsError(try m.migrate(from: legacy))
        try Data("not json".utf8).write(to: m.journalURL)

        let state = launch()
        XCTAssertNil(state.ffi)
        XCTAssertNotNil(state.errorMessage)
        XCTAssertFalse(exists(library), "no library is created")
        XCTAssertTrue(exists(m.journalURL))
        XCTAssertTrue(exists(m.stagingURL))
    }

    func testANewAttemptWaitsForAPendingOne() throws {
        try makeLegacyLibrary(books: 1).close()
        var m = migrator()
        m.interruptAt = .afterInstall
        XCTAssertThrowsError(try m.migrate(from: legacy))
        XCTAssertThrowsError(try migrator().migrate(from: legacy)) {
            guard case .interruptedMigrationNeedsAttention = $0 as? LegacyLibraryMigrator.MigrationError
            else { return XCTFail("unexpected \($0)") }
        }
        XCTAssertTrue(exists(m.journalURL), "the pending migration is untouched")
    }

    func testOnlyOneMigrationRunsAtATime() throws {
        try makeLegacyLibrary(books: 1).close()
        let fd = open(data.appendingPathComponent(".legacy-migration.lock").path, O_CREAT | O_RDWR, 0o600)
        XCTAssertEqual(flock(fd, LOCK_EX | LOCK_NB), 0)
        defer { close(fd) }
        XCTAssertThrowsError(try migrator().migrate(from: legacy)) {
            XCTAssertEqual($0 as? LegacyLibraryMigrator.MigrationError, .alreadyInProgress)
        }
        XCTAssertFalse(exists(library))
    }

    func testLeftoverSidecarsAreSetAsideBeforeInstalling() async throws {
        try makeLegacyLibrary(books: 2).close()
        // A -wal/-shm pair from some other library, with no main file.
        let other = root.appendingPathComponent("other.db")
        let writer = try TokuFFI(path: other.path)
        _ = try writer.addBook(title: "Not mine")
        try FileManager.default.copyItem(
            at: URL(fileURLWithPath: other.path + "-wal"),
            to: URL(fileURLWithPath: library.path + "-wal"))
        try FileManager.default.copyItem(
            at: URL(fileURLWithPath: other.path + "-shm"),
            to: URL(fileURLWithPath: library.path + "-shm"))
        writer.close()

        let state = launch()
        _ = try await state.migrateLegacyLibrary(from: legacy, using: migrator())
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().map(\.title).sorted(),
                       ["Beta book 0", "Beta book 1"])
        let kept = try FileManager.default.contentsOfDirectory(atPath: data.path)
            .filter { $0.hasPrefix("pre-migration-") }
        XCTAssertEqual(kept.count, 1)
        XCTAssertTrue(exists(data.appendingPathComponent(kept[0]).appendingPathComponent("library.db-wal")))
    }

    func testStartingEmptyWaitsForAMigrationInAnotherWindowOrInstance() throws {
        let state = launch()
        let held = try migrator().acquireLock()
        state.startWithEmptyLibrary()
        XCTAssertNil(state.ffi)
        XCTAssertFalse(exists(library), "nothing is created while another migration runs")
        XCTAssertNotNil(state.legacyMigrationNotice)
        withExtendedLifetime(held) {}
    }

    func testACrashAfterOpeningTheInstalledLibraryFinishesOnLaunch() throws {
        try makeLegacyLibrary(books: 3).close()
        _ = try migrator().migrate(from: legacy)
        // The app opened it (WAL files appear) and crashed before committing.
        let opened = try TokuFFI(existingPath: library.path)
        _ = try opened.listBooks()
        let saved = root.appendingPathComponent("sidecars", isDirectory: true)
        try FileManager.default.createDirectory(at: saved, withIntermediateDirectories: true)
        for suffix in ["-wal", "-shm"] where exists(URL(fileURLWithPath: library.path + suffix)) {
            try FileManager.default.copyItem(
                at: URL(fileURLWithPath: library.path + suffix),
                to: saved.appendingPathComponent("library.db" + suffix))
        }
        opened.close()
        for name in try FileManager.default.contentsOfDirectory(atPath: saved.path) {
            let target = data.appendingPathComponent(name)
            try? FileManager.default.removeItem(at: target)
            try FileManager.default.copyItem(at: saved.appendingPathComponent(name), to: target)
        }

        let state = launch()
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertNil(state.errorMessage)
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().count, 3)
        XCTAssertEqual(migrator().readMarker()?.outcome, .migrated)
        XCTAssertFalse(exists(migrator().journalURL))
    }

    func testAFailedCommitShowsNothingAndTryAgainFinishes() async throws {
        try makeLegacyLibrary(books: 2).close()
        let state = launch()
        var m = migrator()
        m.failCommit = true
        do {
            _ = try await state.migrateLegacyLibrary(from: legacy, using: m)
            XCTFail("expected the commit to fail")
        } catch {}
        XCTAssertNil(state.ffi, "an uncommitted library is never shown")
        XCTAssertNotNil(state.errorMessage)
        XCTAssertTrue(exists(m.journalURL))

        state.launch()  // Try Again
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().count, 2)
        XCTAssertEqual(m.readMarker()?.outcome, .migrated)
    }

    func testAStaleChoiceScreenFinishesAnotherInstancesMigrationInsteadOfStartingEmpty() throws {
        try makeLegacyLibrary(books: 2).close()
        let stale = launch()  // Showing the choice.
        var m = migrator()
        m.interruptAt = .afterInstall  // The other instance crashed after installing.
        XCTAssertThrowsError(try m.migrate(from: legacy))

        stale.startWithEmptyLibrary()
        XCTAssertEqual(try XCTUnwrap(stale.ffi).listBooks().count, 2)
        XCTAssertEqual(m.readMarker()?.outcome, .migrated)
    }

    func testRecoveryRecordsTheVerifiedPhaseBeforeOpening() throws {
        try makeLegacyLibrary(books: 2).close()
        var m = migrator()
        m.interruptAt = .afterInstall
        XCTAssertThrowsError(try m.migrate(from: legacy))
        // First recovery verifies and records the phase; then the "open" crashes before commit.
        let lock = try m.acquireLock()
        guard case .installed = try m.resolvePendingMigration(holding: lock) else {
            return XCTFail("expected an installed library")
        }
        withExtendedLifetime(lock) {}
        let journal = try JSONDecoder().decode(
            LegacyLibraryMigrator.Journal.self, from: Data(contentsOf: m.journalURL))
        XCTAssertEqual(journal.installedVerified, true)
    }

    func testAFailedJournalRemovalShowsNothingAndTryAgainFinishes() async throws {
        try makeLegacyLibrary(books: 1).close()
        let state = launch()
        var m = migrator()
        m.failJournalRemoval = true
        do {
            _ = try await state.migrateLegacyLibrary(from: legacy, using: m)
            XCTFail("expected the commit to fail")
        } catch {}
        XCTAssertNil(state.ffi)
        XCTAssertTrue(exists(m.journalURL))

        state.launch()
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().count, 1)
        XCTAssertFalse(exists(m.journalURL))
    }

    // MARK: - Launch decisions

    func testDecliningOpensAnEmptyLibraryAndIsRemembered() throws {
        let state = launch()
        state.startWithEmptyLibrary()
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertNotNil(state.ffi)
        XCTAssertEqual(migrator().readMarker()?.outcome, .declined)
        state.ffi?.close()

        let relaunched = launch()
        XCTAssertEqual(relaunched.launchState, .ready, "no prompt on relaunch (R-01)")
    }

    func testAMissingLibraryAfterADecisionIsReportedNotRecreated() throws {
        try migrator().writeMarker(.init(outcome: .migrated, date: Date()))
        let state = launch()
        guard case .chooseLegacyMigration(let reason) = state.launchState else {
            return XCTFail("expected the choice screen")
        }
        XCTAssertNotNil(reason)
        XCTAssertFalse(exists(library))
    }

    func testALibraryWithDataOpensWithoutAsking() throws {
        let existing = try TokuFFI(path: library.path)
        _ = try existing.addBook(title: "Mine")
        existing.close()
        let state = launch()
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().map(\.title), ["Mine"])
    }

    func testTheMenuCommandRefusesALibraryWithData() throws {
        let state = launch()
        state.startWithEmptyLibrary()
        _ = try XCTUnwrap(state.ffi).addBook(title: "Mine")
        state.returnToLegacyMigrationChoice()
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertNotNil(state.legacyMigrationNotice)
        XCTAssertNotNil(state.ffi)
    }
}
#endif
