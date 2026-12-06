import Foundation
import XCTest
@testable import Toku
import TokuKit

@MainActor
final class AppStateTests: XCTestCase {
    private var dir: URL!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("toku-appstate-\(UUID().uuidString)", isDirectory: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    func testDefaultLibraryLivesInApplicationSupport() {
        let path = AppState.defaultDataDirectory().path
        // A test run may point the hosted app elsewhere with TOKU_DATA_DIR.
        if ProcessInfo.processInfo.environment[AppState.dataDirectoryEnvironmentKey] == nil {
            XCTAssertTrue(path.hasSuffix("Application Support/com.kafkade.toku"), path)
        }
    }

    func testCreatesTheLibraryAndOpensItAgain() throws {
        let first = AppState(dataDirectory: dir, legacyMigration: .disabled)
        XCTAssertNil(first.errorMessage)
        let ffi = try XCTUnwrap(first.ffi)
        XCTAssertTrue(
            FileManager.default.fileExists(atPath: AppState.databasePath(in: dir)))
        _ = try ffi.addBook(title: "Persisted", author: "Someone")
        ffi.close()

        let second = AppState(dataDirectory: dir, legacyMigration: .disabled)
        let books = try XCTUnwrap(second.ffi).listBooks()
        XCTAssertEqual(books.map(\.title), ["Persisted"])
        XCTAssertNotNil(second.libraryVM)
        XCTAssertNotNil(second.importVM)
    }

    func testIOSNeverOffersTheLegacyMigration() {
        #if os(iOS)
        XCTAssertEqual(AppState.defaultLegacyMigrationPolicy(), .disabled)
        #endif
    }

    func testFreshInstallWithoutTheOfferCreatesAnEmptyLibrary() throws {
        let state = AppState(dataDirectory: dir, legacyMigration: .disabled)
        XCTAssertEqual(state.launchState, .ready)
        XCTAssertNil(state.errorMessage)
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().count, 0)
    }

    func testAMissingLibraryAfterTheFirstLaunchIsReportedNotRecreated() throws {
        let first = AppState(dataDirectory: dir, legacyMigration: .disabled)
        _ = try XCTUnwrap(first.ffi).addBook(title: "Mine")
        first.ffi?.close()
        try FileManager.default.removeItem(atPath: AppState.databasePath(in: dir))

        let second = AppState(dataDirectory: dir, legacyMigration: .disabled)
        XCTAssertNil(second.ffi)
        XCTAssertTrue(second.libraryFileMissing)
        XCTAssertNotNil(second.errorMessage)
        XCTAssertFalse(FileManager.default.fileExists(atPath: AppState.databasePath(in: dir)))

        second.startNewLibrary()
        XCTAssertNotNil(second.ffi)
        XCTAssertEqual(try XCTUnwrap(second.ffi).listBooks().count, 0)
        // The old WAL (if any) was set aside, not replayed into the new library.
        XCTAssertFalse(second.libraryFileMissing)
    }

    func testReportsAnUnopenableLibrary() throws {
        // A regular file where the directory should be: the library can't be created.
        try FileManager.default.createDirectory(
            at: dir.deletingLastPathComponent(), withIntermediateDirectories: true)
        try Data("not a directory".utf8).write(to: dir)
        let state = AppState(dataDirectory: dir, legacyMigration: .disabled)
        XCTAssertNil(state.ffi)
        XCTAssertNotNil(state.errorMessage)
    }

    // MARK: - Restore (R-12)

    /// A library with "Before" in it, backed up; then "After" added. Returns the backup.
    private func libraryWithBackup() async throws -> (AppState, URL) {
        let state = AppState(dataDirectory: dir, legacyMigration: .disabled)
        let ffi = try XCTUnwrap(state.ffi)
        _ = try ffi.addBook(title: "Before", author: "Someone")
        let backup = dir.appendingPathComponent("backup.zip")
        _ = try ffi.writeBackup(
            to: backup, key: try TokuFFI.newBackupKey(passphrase: "passphrase words"))
        _ = try ffi.addBook(title: "After", author: "Someone")
        return (state, backup)
    }

    private func stage(_ backup: URL) throws -> StagedRestore {
        try TokuFFI.stageRestore(
            from: backup,
            key: try TokuFFI.backupKey(for: backup, passphrase: "passphrase words"),
            libraryPath: AppState.databasePath(in: dir))
    }

    func testARestoreReplacesTheOpenLibraryAndReopensIt() async throws {
        let (state, backup) = try await libraryWithBackup()
        let staged = try stage(backup)

        try await state.installRestore(staged)
        XCTAssertNil(state.errorMessage)
        XCTAssertEqual(try XCTUnwrap(state.ffi).listBooks().map(\.title), ["Before"])
        XCTAssertNotNil(state.restoreNotice)
        XCTAssertFalse(
            FileManager.default.fileExists(
                atPath: dir.appendingPathComponent("restore-previous").path),
            "committed")
    }

    func testARestoreInstalledBeforeAQuitIsKeptAtLaunch() async throws {
        let (state, backup) = try await libraryWithBackup()
        _ = try stage(backup)
        try XCTUnwrap(state.ffi).close()
        // The app quit right after the swap, before committing.
        try TokuFFI.installRestore(libraryPath: AppState.databasePath(in: dir))

        let relaunched = AppState(dataDirectory: dir, legacyMigration: .disabled)
        XCTAssertNil(relaunched.errorMessage)
        XCTAssertEqual(try XCTUnwrap(relaunched.ffi).listBooks().map(\.title), ["Before"])
        XCTAssertFalse(
            FileManager.default.fileExists(
                atPath: dir.appendingPathComponent("restore-journal.json").path))
    }

    func testARestoreInterruptedMidSwapIsUndoneAtLaunch() async throws {
        let (state, backup) = try await libraryWithBackup()
        _ = try stage(backup)
        try XCTUnwrap(state.ffi).close()
        // The app died after moving the library aside, before the restored one was in place.
        let previous = dir.appendingPathComponent("restore-previous")
        try FileManager.default.createDirectory(at: previous, withIntermediateDirectories: true)
        try Data(#"{"phase":"swapping","library":"library.db"}"#.utf8)
            .write(to: dir.appendingPathComponent("restore-journal.json"))
        try FileManager.default.moveItem(
            at: URL(fileURLWithPath: AppState.databasePath(in: dir)),
            to: previous.appendingPathComponent("library.db"))

        let relaunched = AppState(dataDirectory: dir, legacyMigration: .disabled)
        XCTAssertNil(relaunched.errorMessage)
        XCTAssertEqual(
            Set(try XCTUnwrap(relaunched.ffi).listBooks().map(\.title)), ["Before", "After"])
    }
}
