import Foundation
import XCTest
@testable import TokuKit

/// N-06 at the TokuKit layer (#279): the calls the library, book, and statistics screens make,
/// FFI plus JSON decoding, on the performance library (5,000 books, 50,000 progress entries).
/// They run everywhere so a regression shows in the test log; the 100 ms budget is asserted
/// only when measuring on purpose (`TOKU_PERF=1`), since shared CI runners vary too much.
final class PerformanceTests: XCTestCase {
    private static var dir: URL!
    private static var ffi: TokuFFI!
    private static let budget: TimeInterval = 0.1

    override class func setUp() {
        super.setUp()
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-perf-\(UUID().uuidString)")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let path = dir.appendingPathComponent("library.db").path
        do {
            try TokuFFI.createPerfLibrary(atPath: path, books: 5_000, progress: 50_000)
            ffi = try TokuFFI(existingPath: path)
        } catch {
            ffi = nil
        }
    }

    override class func tearDown() {
        ffi?.close()
        ffi = nil
        try? FileManager.default.removeItem(at: dir)
        super.tearDown()
    }

    private var ffi: TokuFFI {
        get throws {
            try XCTUnwrap(Self.ffi, "the performance library couldn't be created")
        }
    }

    func testFirstPageByTitle() throws {
        let ffi = try ffi
        try timed { _ = try ffi.queryBooks(BookQuery(limit: LibraryViewModel.pageSize)) }
    }

    func testFirstPageByAuthor() throws {
        let ffi = try ffi
        try timed {
            _ = try ffi.queryBooks(BookQuery(sort: .author, limit: LibraryViewModel.pageSize))
        }
    }

    func testSearch() throws {
        let ffi = try ffi
        let page = try ffi.queryBooks(BookQuery(text: "river", limit: LibraryViewModel.pageSize))
        XCTAssertGreaterThan(page.total, 0)
        try timed {
            _ = try ffi.queryBooks(BookQuery(text: "river", limit: LibraryViewModel.pageSize))
        }
    }

    func testBookDetail() throws {
        let ffi = try ffi
        let read = try ffi.queryBooks(BookQuery(status: .read, limit: 10)).books
        let id = try XCTUnwrap(read.first?.id)
        try timed { _ = try ffi.getBookDetail(id: id) }
    }

    func testStatsAllTime() throws {
        let ffi = try ffi
        try timed { _ = try ffi.getStats() }
    }

    func testStatsThisYear() throws {
        let ffi = try ffi
        try timed { _ = try ffi.getStats(year: StatsViewModel.currentYear) }
    }

    /// Measure `body` (XCTest's clock metric, in the test log) and, with `TOKU_PERF=1`, check
    /// the median against the budget.
    private func timed(
        file: StaticString = #filePath, line: UInt = #line, _ body: () throws -> Void
    ) throws {
        try body()  // Warm up.
        var samples: [TimeInterval] = []
        var failure: Error?
        measure(metrics: [XCTClockMetric()]) {
            let start = Date()
            do { try body() } catch { failure = error }
            samples.append(Date().timeIntervalSince(start))
        }
        if let failure { throw failure }
        guard ProcessInfo.processInfo.environment["TOKU_PERF"] == "1" else { return }
        let median = samples.sorted()[samples.count / 2]
        XCTAssertLessThan(median, Self.budget, "median \(Int(median * 1000)) ms", file: file, line: line)
    }
}
