import Foundation
import XCTest
@testable import TokuKit

/// Goodreads import flow: preview → commit → re-import, cancellation, and staging.
@MainActor
final class ImportViewModelTests: XCTestCase {
    private var dir: URL!
    private var ffi: TokuFFI!

    /// The importer's 8-row fixture (`crates/toku-import/tests/fixtures/goodreads`).
    private let fixture: URL = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()  // TokuKitTests
        .deletingLastPathComponent()  // Tests
        .deletingLastPathComponent()  // TokuKit
        .deletingLastPathComponent()  // toku-apple
        .deletingLastPathComponent()  // repo root
        .appendingPathComponent("crates/toku-import/tests/fixtures/goodreads/export.csv")

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-import-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        ffi = try TokuFFI(path: dir.appendingPathComponent("toku.db").path)
    }

    override func tearDown() async throws {
        ffi.close()
        ffi = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func waitFor(
        _ description: String,
        timeout: TimeInterval = 15,
        _ condition: () -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition() {
            if Date() > deadline { return XCTFail("timed out waiting for \(description)") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    private func previewReport(_ vm: ImportViewModel) -> ImportReport? {
        if case .preview(_, let report) = vm.phase { return report }
        return nil
    }

    func testPreviewCommitAndReimport() async throws {
        XCTAssertTrue(FileManager.default.fileExists(atPath: fixture.path), fixture.path)
        var refreshes = 0
        let vm = ImportViewModel(ffi: ffi, onLibraryChanged: { refreshes += 1 })

        vm.selectFile(fixture)
        try await waitFor("preview") { previewReport(vm) != nil }
        let preview = try XCTUnwrap(previewReport(vm))
        XCTAssertTrue(preview.dryRun)
        XCTAssertEqual(preview.imported, 8)
        XCTAssertTrue(preview.hasChanges)
        XCTAssertFalse(preview.warnings.isEmpty, "the fixture has an unreadable Date Added")
        XCTAssertEqual(try ffi.listBooks().count, 0, "preview must not write")
        XCTAssertEqual(refreshes, 0)

        vm.commit()
        try await waitFor("finished") {
            if case .finished = vm.phase { return true }
            return false
        }
        XCTAssertEqual(try ffi.listBooks().count, 8)
        XCTAssertEqual(refreshes, 1)

        // Same file again: nothing new, nothing to commit.
        vm.selectFile(fixture)
        try await waitFor("second preview") { previewReport(vm) != nil }
        let again = try XCTUnwrap(previewReport(vm))
        XCTAssertEqual(again.imported, 0)
        XCTAssertEqual(again.skipped, 8)
        XCTAssertFalse(again.hasChanges)
        vm.commit()  // ignored: nothing to import
        XCTAssertNotNil(previewReport(vm))
        XCTAssertEqual(try ffi.listBooks().count, 8)
        XCTAssertEqual(refreshes, 1)
    }

    /// A file whose only book is already in the library by ISBN (added by hand) can still be
    /// imported: that records its Goodreads id and adds nothing.
    func testABookAddedByISBNIsRecognizedAndALinkOnlyImportCommits() async throws {
        _ = try ffi.addBook(NewBook(title: "Dune", authors: ["Frank Herbert"], isbns: ["0441172717"]))
        let csv = dir.appendingPathComponent("dune.csv")
        try Data(
            """
            Book Id,Title,Author,ISBN,ISBN13,My Rating,Exclusive Shelf,Bookshelves
            3,Dune,Frank Herbert,,="9780441172719",5,read,classics

            """.utf8
        ).write(to: csv)
        var refreshes = 0
        let vm = ImportViewModel(ffi: ffi, onLibraryChanged: { refreshes += 1 })

        vm.selectFile(csv)
        try await waitFor("preview") { previewReport(vm) != nil }
        let preview = try XCTUnwrap(previewReport(vm))
        XCTAssertEqual([preview.imported, preview.skipped, preview.linked], [0, 1, 1])
        XCTAssertTrue(preview.hasChanges, "recording the Goodreads id is worth committing")

        vm.commit()
        try await waitFor("finished") {
            if case .finished = vm.phase { return true }
            return false
        }
        XCTAssertEqual(try ffi.listBooks().count, 1)
        XCTAssertEqual(refreshes, 1)

        vm.selectFile(csv)
        try await waitFor("second preview") { previewReport(vm) != nil }
        let again = try XCTUnwrap(previewReport(vm))
        XCTAssertEqual([again.imported, again.skipped, again.linked], [0, 1, 0])
        XCTAssertFalse(again.hasChanges)
    }

    /// Choosing (or dropping) another file while an import commits must not lose the
    /// import's result or its library refresh.
    func testChoosingAFileDuringCommitIsIgnored() async throws {
        var refreshes = 0
        let vm = ImportViewModel(ffi: ffi, onLibraryChanged: { refreshes += 1 })
        vm.selectFile(fixture)
        try await waitFor("preview") { previewReport(vm) != nil }

        vm.commit()
        vm.selectFile(dir.appendingPathComponent("other.csv"))
        guard case .importing = vm.phase else {
            return XCTFail("selection during commit should be ignored, got \(vm.phase)")
        }
        try await waitFor("finished") {
            if case .finished = vm.phase { return true }
            return false
        }
        XCTAssertEqual(refreshes, 1)
        XCTAssertEqual(try ffi.listBooks().count, 8)
    }

    func testResetDiscardsTheChosenFile() async throws {
        let vm = ImportViewModel(ffi: ffi)
        vm.selectFile(fixture)
        try await waitFor("preview") { previewReport(vm) != nil }
        vm.reset()
        guard case .idle = vm.phase else { return XCTFail("expected idle, got \(vm.phase)") }
        vm.commit()
        XCTAssertEqual(try ffi.listBooks().count, 0)
    }

    func testMissingFileFailsWithMessage() async throws {
        let vm = ImportViewModel(ffi: ffi)
        vm.selectFile(dir.appendingPathComponent("does-not-exist.csv"))
        try await waitFor("failure") {
            if case .failed = vm.phase { return true }
            return false
        }
    }

    func testCancelledImportWritesNothing() throws {
        let op = TokuOperation()
        op.cancel()
        XCTAssertThrowsError(
            try ffi.importGoodreads(csvPath: fixture.path, dryRun: false, operation: op)
        ) { error in
            guard case TokuError.cancelled = error else {
                return XCTFail("expected .cancelled, got \(error)")
            }
        }
        XCTAssertEqual(try ffi.listBooks().count, 0)
    }

    func testOperationReportsProgress() throws {
        let op = TokuOperation()
        _ = try ffi.importGoodreads(csvPath: fixture.path, dryRun: true, operation: op)
        XCTAssertEqual(op.progress.done, 8)
        XCTAssertEqual(op.progress.total, 8)
    }

    func testStagedCopyIsDeletedWhenReleased() throws {
        var staged: StagedImportFile? = try StagedImportFile(copying: fixture)
        let directory = try XCTUnwrap(staged?.directory)
        XCTAssertEqual(staged?.fileName, "export.csv")
        XCTAssertTrue(FileManager.default.fileExists(atPath: try XCTUnwrap(staged?.path)))
        staged = nil
        XCTAssertFalse(FileManager.default.fileExists(atPath: directory.path))
    }
}
