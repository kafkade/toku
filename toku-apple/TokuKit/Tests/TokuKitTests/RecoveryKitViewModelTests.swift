import Foundation
import XCTest
@testable import TokuKit

/// The recovery kit screen's gating (D2 A, D3 A) and the kit it shows (#273).
@MainActor
final class RecoveryKitViewModelTests: XCTestCase {
    private func kit() -> RecoveryKit {
        RecoveryKit(code: "TKS1-AAAAA", libraryShortId: "ABCDEFGH", createdAt: "2026-12-22", document: "…")
    }

    func testContinueNeedsTheKitKeptAndConfirmed() async {
        var confirmations = 0
        let vm = RecoveryKitViewModel(kit: kit()) { confirmations += 1 }
        XCTAssertFalse(vm.canContinue)
        vm.confirmed = true
        XCTAssertFalse(vm.canContinue, "confirming without saving or sharing isn't enough")
        await vm.continueToSync()
        XCTAssertEqual(confirmations, 0)

        vm.markKept(.shared)
        XCTAssertTrue(vm.canContinue)
        await vm.continueToSync()
        await vm.continueToSync()
        XCTAssertEqual(confirmations, 1, "kit_confirmed is sent once")
        XCTAssertFalse(vm.canContinue)
    }

    func testSavingAlsoCounts() {
        let vm = RecoveryKitViewModel(kit: kit()) {}
        vm.markKept(.saved)
        vm.confirmed = true
        XCTAssertTrue(vm.canContinue)
    }

    /// End to end through the driver and fakes: the kit loads for the new library, confirming
    /// starts sync, and it can't be rendered again.
    func testTheKitIsShownOnceThenSyncStarts() async throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-kit-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let ffi = try TokuFFI(path: dir.appendingPathComponent("library.db").path)
        defer { ffi.close() }
        let driver = try EnrollmentDriver(
            ffi: ffi, keyStore: FakeKeyStore(), account: FakeAccount(), remote: FakeRemote(),
            environment: .production)
        var shown = 0
        var started = 0
        driver.onShowKit = { shown += 1 }
        driver.onStartSync = { started += 1 }

        await driver.turnOn()
        XCTAssertEqual(driver.status.state, .awaitingKitConfirmation)
        XCTAssertEqual(shown, 1)
        XCTAssertEqual(started, 0)

        let vm = try RecoveryKitViewModel.load(ffi: ffi) { await driver.confirmKit() }
        XCTAssertTrue(vm.kit.code.hasPrefix("TKS1-"))
        XCTAssertNoThrow(try TokuFFI.decodeRecoveryKit(vm.kit.code))
        vm.markKept(.saved)
        vm.confirmed = true
        await vm.continueToSync()
        XCTAssertEqual(driver.status.state, .enrolled)
        XCTAssertEqual(started, 1)
        XCTAssertThrowsError(try RecoveryKitViewModel.load(ffi: ffi) {}, "shown once")
    }

    func testARefusedKitSaysWhy() {
        XCTAssertThrowsError(try TokuFFI.decodeRecoveryKit("TKS2-AAAAA")) { error in
            XCTAssertEqual((error as? RecoveryKitError)?.error, .newerVersion)
        }
        XCTAssertThrowsError(try TokuFFI.decodeRecoveryKit("hello")) { error in
            XCTAssertEqual((error as? RecoveryKitError)?.error, .notAKit)
        }
    }
}
