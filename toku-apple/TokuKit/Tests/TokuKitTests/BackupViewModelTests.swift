import Foundation
import XCTest
@testable import TokuKit

/// Backup → restore through the view model and the XCFramework (R-12), and exports.
@MainActor
final class BackupViewModelTests: XCTestCase {
    private var dir: URL!
    private var libraryPath: String!
    private var ffi: TokuFFI?

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-backup-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        libraryPath = dir.appendingPathComponent("library.db").path
        try TokuFFI.createDemoLibrary(atPath: libraryPath)
        ffi = try TokuFFI(existingPath: libraryPath)
    }

    override func tearDown() async throws {
        ffi?.close()
        ffi = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func waitFor(
        _ description: String, timeout: TimeInterval = 30, _ condition: () -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition() {
            if Date() > deadline { return XCTFail("timed out waiting for \(description)") }
            try await Task.sleep(nanoseconds: 20_000_000)
        }
    }

    private func makeViewModel() -> BackupViewModel {
        let vm = BackupViewModel(libraryPath: libraryPath) { [weak self] in self?.ffi }
        // As the app does: close the library, swap it, reopen, commit.
        vm.install = { [weak self] _ in
            guard let self else { return }
            self.ffi?.close()
            self.ffi = nil
            try TokuFFI.installRestore(libraryPath: self.libraryPath)
            self.ffi = try TokuFFI(existingPath: self.libraryPath)
            try TokuFFI.commitRestore(libraryPath: self.libraryPath)
        }
        return vm
    }

    private func titles() throws -> Set<String> {
        Set(try XCTUnwrap(ffi).listBooks().map(\.title))
    }

    func testBackUpChangeAndRestoreWithThePassphrase() async throws {
        let vm = makeViewModel()
        let before = try titles()

        vm.backUp(passphrase: "short")
        guard case .failed = vm.backupPhase else { return XCTFail("short passphrase accepted") }

        vm.backUp(passphrase: "a long enough passphrase")
        try await waitFor("backup") {
            if case .ready = vm.backupPhase { return true }
            if case .failed = vm.backupPhase { return true }
            return false
        }
        guard case .ready(let file, let summary) = vm.backupPhase else {
            return XCTFail("backup failed: \(vm.backupPhase)")
        }
        XCTAssertTrue(summary.encrypted)
        XCTAssertEqual(file.pathExtension, "zip")

        // Keep a copy (as saving to Files would), then change the library.
        let saved = dir.appendingPathComponent("saved.zip")
        try FileManager.default.copyItem(at: file, to: saved)
        vm.discardBackup()
        XCTAssertFalse(FileManager.default.fileExists(atPath: file.path))
        let dune = try XCTUnwrap(try XCTUnwrap(ffi).listBooks().first { $0.title == "Dune" })
        try XCTUnwrap(ffi).deleteBook(id: dune.id)
        XCTAssertFalse(try titles().contains("Dune"))

        vm.selectBackup(saved)
        try await waitFor("passphrase prompt") {
            if case .needsPassphrase = vm.restorePhase { return true }
            return false
        }
        vm.unlock(passphrase: "not the passphrase")
        try await waitFor("wrong passphrase") {
            if case .needsPassphrase(_, _, let error) = vm.restorePhase { return error != nil }
            return false
        }
        XCTAssertFalse(try titles().contains("Dune"), "nothing restored yet")

        vm.unlock(passphrase: "a long enough passphrase")
        try await waitFor("verified restore") {
            if case .confirm = vm.restorePhase { return true }
            return false
        }
        guard case .confirm(_, let staged) = vm.restorePhase else { return }
        XCTAssertEqual(staged.counts.books, summary.counts.books)
        XCTAssertFalse(try titles().contains("Dune"), "staging doesn't touch the library")

        await vm.confirmRestore()
        guard case .finished = vm.restorePhase else {
            return XCTFail("restore failed: \(vm.restorePhase)")
        }
        XCTAssertEqual(try titles(), before)
    }

    func testCancellingARestoreKeepsTheLibrary() async throws {
        let vm = makeViewModel()
        vm.backUp(passphrase: "a long enough passphrase")
        try await waitFor("backup") {
            if case .ready = vm.backupPhase { return true }
            return false
        }
        guard case .ready(let file, _) = vm.backupPhase else { return }
        let dune = try XCTUnwrap(try XCTUnwrap(ffi).listBooks().first { $0.title == "Dune" })
        try XCTUnwrap(ffi).deleteBook(id: dune.id)

        vm.selectBackup(file)
        try await waitFor("passphrase prompt") {
            if case .needsPassphrase = vm.restorePhase { return true }
            return false
        }
        vm.unlock(passphrase: "a long enough passphrase")
        try await waitFor("verified restore") {
            if case .confirm = vm.restorePhase { return true }
            return false
        }
        vm.resetRestore()
        XCTAssertEqual(vm.restorePhase, .idle)
        XCTAssertFalse(try titles().contains("Dune"))
        XCTAssertFalse(
            FileManager.default.fileExists(atPath: libraryPath + ".restore-staged"),
            "the staged library is deleted")
    }

    func testAFileThatIsntABackupIsReported() async throws {
        let vm = makeViewModel()
        let file = dir.appendingPathComponent("notes.zip")
        try Data("not a zip".utf8).write(to: file)
        vm.selectBackup(file)
        try await waitFor("failure") {
            if case .failed = vm.restorePhase { return true }
            return false
        }
        guard case .failed(let message) = vm.restorePhase else { return }
        XCTAssertTrue(message.contains("isn't a toku backup"), message)
    }

    func testExportsJSONAndCSV() async throws {
        let vm = makeViewModel()
        for format in ExportFormat.allCases {
            vm.export(as: format)
            try await waitFor("\(format) export") {
                if case .ready = vm.exportPhase { return true }
                if case .failed = vm.exportPhase { return true }
                return false
            }
            guard case .ready(let url, _) = vm.exportPhase else {
                return XCTFail("\(format) export failed: \(vm.exportPhase)")
            }
            XCTAssertEqual(url.pathExtension, format.fileExtension)
            XCTAssertTrue(try String(contentsOf: url, encoding: .utf8).contains("Dune"))
            vm.discardExport()
            XCTAssertFalse(FileManager.default.fileExists(atPath: url.path))
        }
    }
}
