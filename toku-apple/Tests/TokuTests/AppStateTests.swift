import Foundation
import XCTest
@testable import Toku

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
}
