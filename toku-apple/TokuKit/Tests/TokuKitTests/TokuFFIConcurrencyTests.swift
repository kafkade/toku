import Foundation
import XCTest
@testable import TokuKit

final class TokuFFIConcurrencyTests: XCTestCase {
    private var dir: URL!

    override func setUpWithError() throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-tests-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDownWithError() throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func openLibrary() throws -> TokuFFI {
        try TokuFFI(path: dir.appendingPathComponent("toku.db").path)
    }

    /// View models call from their own queues; the owner queue keeps calls from overlapping.
    func testCallsFromManyQueuesAreSerialized() throws {
        let ffi = try openLibrary()
        let errors = ErrorLog()
        DispatchQueue.concurrentPerform(iterations: 40) { i in
            do {
                _ = try ffi.addBook(title: "Book \(i)", author: "Author \(i % 5)")
                _ = try ffi.listBooks()
                _ = try ffi.searchBooks(query: "Book")
            } catch {
                errors.append(error)
            }
        }
        XCTAssertTrue(errors.isEmpty, "unexpected errors: \(errors.all)")
        XCTAssertEqual(try ffi.listBooks().count, 40)
    }

    func testCallsAfterCloseThrowClosed() throws {
        let ffi = try openLibrary()
        _ = try ffi.addBook(title: "Before close")
        ffi.close()
        ffi.close()
        XCTAssertThrowsError(try ffi.listBooks()) { error in
            guard case TokuError.closed = error else {
                return XCTFail("expected .closed, got \(error)")
            }
        }
    }

    /// Closing (locking) while other queues are mid-call: every call either succeeds or
    /// reports `.closed`; nothing crashes.
    func testCloseRacingWithCallsFromOtherQueues() throws {
        let ffi = try openLibrary()
        let errors = ErrorLog()
        let group = DispatchGroup()
        for worker in 0..<4 {
            DispatchQueue.global().async(group: group) {
                for i in 0..<200 {
                    do {
                        _ = try ffi.addBook(title: "w\(worker)-\(i)")
                        _ = try ffi.listBooks()
                    } catch TokuError.closed {
                        return
                    } catch {
                        errors.append(error)
                        return
                    }
                }
            }
        }
        usleep(5_000)
        ffi.close()
        XCTAssertEqual(group.wait(timeout: .now() + 30), .success)
        XCTAssertTrue(errors.isEmpty, "unexpected errors: \(errors.all)")
    }
}

/// Thread-safe error collector for the tests above.
private final class ErrorLog: @unchecked Sendable {
    private let lock = NSLock()
    private var errors: [Error] = []

    func append(_ error: Error) {
        lock.lock()
        errors.append(error)
        lock.unlock()
    }

    var all: [Error] {
        lock.lock()
        defer { lock.unlock() }
        return errors
    }

    var isEmpty: Bool { all.isEmpty }
}
