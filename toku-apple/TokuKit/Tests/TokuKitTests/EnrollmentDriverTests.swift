import Foundation
import XCTest
@testable import TokuKit

/// The enrollment driver with fake services (#273): it runs the core's actions in order,
/// feeds results back, and touches no service before the reader turns sync on.
@MainActor
final class EnrollmentDriverTests: XCTestCase {
    private var dir: URL!
    private var ffi: TokuFFI!
    private var keys: FakeKeyStore!
    private var account: FakeAccount!
    private var remote: FakeRemote!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-enrollment-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        ffi = try TokuFFI(path: dir.appendingPathComponent("library.db").path)
        keys = FakeKeyStore()
        account = FakeAccount()
        remote = FakeRemote()
    }

    override func tearDown() async throws {
        ffi.close()
        ffi = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func driver() throws -> EnrollmentDriver {
        try EnrollmentDriver(
            ffi: ffi, keyStore: keys, account: account, remote: remote, environment: .production)
    }

    /// SC-002: launch, foreground, and account-change refreshes while sync is off touch no
    /// service.
    func testNoServiceCallsBeforeTurnOn() async throws {
        let driver = try driver()
        XCTAssertEqual(driver.status.state, .off)
        await driver.refresh()
        await driver.refresh()
        XCTAssertEqual(driver.status.state, .off)
        XCTAssertEqual(account.statusCalls, 0)
        XCTAssertEqual(remote.lookCalls, 0)
        XCTAssertEqual(remote.createCalls, 0)
        XCTAssertTrue(keys.calls.isEmpty)
    }

    func testTurningOnChecksTheAccountFirst() async throws {
        let driver = try driver()
        remote.offline = true
        await driver.turnOn()
        XCTAssertEqual(account.statusCalls, 1)
        XCTAssertEqual(driver.status.state, .checking)
        XCTAssertEqual(remote.createCalls, 0)
    }

    /// FR-014: launch, foreground, and an account change each look again.
    func testLaunchForegroundAndAccountChangeRefresh() async throws {
        let driver = try driver()
        remote.offline = true
        await driver.turnOn()
        XCTAssertEqual(account.statusCalls, 1)

        await driver.start()  // launch
        XCTAssertEqual(account.statusCalls, 2)
        await driver.refresh()  // foreground
        XCTAssertEqual(account.statusCalls, 3)

        account.change(to: .available(accountID: "_bob"))
        for _ in 0..<200 where account.statusCalls < 4 {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(account.statusCalls, 4)
        XCTAssertEqual(driver.status.state, .checking)
    }

    /// FR-007: a mistyped kit is reported from decode, before iCloud or the Keychain is touched.
    func testATypoIsReportedWithoutCallingAnyService() async throws {
        let driver = try driver()
        // The all-zero key's kit is TKS1- and ten groups of AAAAA, then AAAA; change one letter.
        let zeroKit = "TKS1-" + Array(repeating: "AAAAA", count: 10).joined(separator: "-") + "-AAAA"
        XCTAssertNoThrow(try TokuFFI.decodeRecoveryKit(zeroKit))
        let typo = zeroKit.replacingOccurrences(of: "TKS1-AAAAA", with: "TKS1-AABAA")

        await driver.submitKit(typo)
        XCTAssertEqual(driver.kitProblem?.reason, .kitTypo)
        XCTAssertEqual(driver.status.state, .off)
        XCTAssertEqual(account.statusCalls, 0)
        XCTAssertEqual(remote.lookCalls, 0)
        XCTAssertTrue(keys.calls.isEmpty)
    }

    /// FR-006, SC-003: a device whose Keychain never got the key enrolls from the typed kit and
    /// stores the key; nothing new is created.
    func testAKitEnrollsADeviceWithoutTheKey() async throws {
        let first = try driver()
        await first.turnOn()
        // The kit can only be rendered while it's being shown, before the reader confirms it.
        let held = try XCTUnwrap(try ffi.enrollmentKey())
        let code = try ffi.renderRecoveryKit(key: held).code
        await first.confirmKit()
        XCTAssertEqual(first.status.state, .enrolled)

        let otherFFI = try TokuFFI(path: dir.appendingPathComponent("other.db").path)
        defer { otherFFI.close() }
        let otherKeys = FakeKeyStore()
        let second = try EnrollmentDriver(
            ffi: otherFFI, keyStore: otherKeys, account: account, remote: remote,
            environment: .production)
        await second.turnOn()
        XCTAssertNil(second.lastError)
        XCTAssertEqual(second.status.state, .awaitingKey)

        await second.submitKit(code.lowercased())
        XCTAssertNil(second.kitProblem)
        XCTAssertEqual(second.status.state, .enrolled)
        XCTAssertEqual(second.status.libraryId, first.status.libraryId)
        XCTAssertEqual(otherKeys.storedLibraries.count, 1)
        XCTAssertEqual(remote.createCalls, 1)
    }
}
