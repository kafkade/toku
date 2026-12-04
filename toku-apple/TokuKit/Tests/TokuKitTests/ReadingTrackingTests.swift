import Foundation
import XCTest
@testable import TokuKit

/// Reading tracking (R-08) through the view model, on the shared demo fixture.
@MainActor
final class ReadingTrackingTests: XCTestCase {
    private var dir: URL!
    private var ffi: TokuFFI!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-reading-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let path = dir.appendingPathComponent("library.db").path
        try TokuFFI.createDemoLibrary(atPath: path)
        ffi = try TokuFFI(existingPath: path)
    }

    override func tearDown() async throws {
        ffi.close()
        ffi = nil
        try? FileManager.default.removeItem(at: dir)
    }

    private func loaded(_ title: String) async throws -> BookDetailViewModel {
        let id = try XCTUnwrap(try ffi.queryBooks(BookQuery(text: title)).books.first?.id)
        let vm = BookDetailViewModel(ffi: ffi)
        vm.loadBook(id: id)
        try await waitFor(vm) { $0.current != nil }
        return vm
    }

    private func waitFor(
        _ vm: BookDetailViewModel, _ condition: (BookDetailViewModel) -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(10)
        while !condition(vm) {
            if Date() > deadline { return XCTFail("timed out") }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    func testStartLogFinishAndDeleteProgress() async throws {
        let vm = try await loaded("neuromancer")
        var changes = 0
        vm.onChanged = { changes += 1 }
        XCTAssertEqual(vm.current?.availableTransitions, [.reading])

        try await vm.changeStatus(bookID: vm.requestedID!, to: .reading)
        try await waitFor(vm) { $0.book?.status == .reading }
        XCTAssertEqual(vm.current?.availableTransitions, [.read, .onHold, .abandoned])
        XCTAssertNotNil(vm.current?.openSession)

        try await vm.logProgress(bookID: vm.requestedID!, type: .page, value: 100)
        try await waitFor(vm) { $0.current?.latest(.page)?.value == 100 }

        try await vm.finish(bookID: vm.requestedID!, day: nil, rating: 9, notes: "Cyberspace!")
        try await waitFor(vm) { $0.book?.status == .read }
        let detail = try XCTUnwrap(vm.current)
        XCTAssertEqual(detail.book.rating, 9)
        XCTAssertNil(detail.openSession)
        XCTAssertEqual(detail.sessions.first?.rating, 9)
        XCTAssertEqual(detail.sessions.first?.notes, "Cyberspace!")
        XCTAssertTrue(detail.currentProgress.isEmpty, "the reading is finished")

        let entry = try XCTUnwrap(detail.recentProgress.first)
        try await vm.deleteProgress(bookID: vm.requestedID!, entryID: entry.id)
        try await waitFor(vm) { $0.current?.recentProgress.isEmpty == true }
        XCTAssertEqual(changes, 4)

        let stats = try ffi.getStats(year: StatsViewModel.currentYear)
        XCTAssertEqual(stats.periodFinishes, 3)
        XCTAssertEqual(stats.periodFinishedPages, 1792 + 271)
    }

    func testRejectionsKeepTheBookAndSurfaceTheMessage() async throws {
        let vm = try await loaded("dune")  // Read
        do {
            try await vm.logProgress(bookID: vm.requestedID!, type: .page, value: 10)
            XCTFail("expected a rejection")
        } catch TokuError.invalid(let message) {
            XCTAssertTrue(message.contains("while reading"), message)
        }
        do {
            try await vm.changeStatus(bookID: vm.requestedID!, to: .onHold)
            XCTFail("expected a rejection")
        } catch TokuError.invalid(let message) {
            XCTAssertTrue(message.contains("can't be marked On Hold"), message)
        }
        let reading = try await loaded("hail mary")  // Reading, 496 pages
        do {
            try await reading.logProgress(bookID: reading.requestedID!, type: .page, value: 500)
            XCTFail("expected a rejection")
        } catch TokuError.invalid(let message) {
            XCTAssertTrue(message.contains("496 pages"), message)
        }
        XCTAssertEqual(reading.current?.latest(.page)?.value, 250)
    }

    func testHoldAndResumeContinueTheSameReading() async throws {
        let vm = try await loaded("hail mary")
        let open = try XCTUnwrap(vm.current?.openSessionId)
        try await vm.changeStatus(bookID: vm.requestedID!, to: .onHold)
        try await waitFor(vm) { $0.book?.status == .onHold }
        try await vm.changeStatus(bookID: vm.requestedID!, to: .reading)
        try await waitFor(vm) { $0.book?.status == .reading }
        XCTAssertEqual(vm.current?.openSessionId, open)
        XCTAssertEqual(vm.current?.latest(.page)?.value, 250)
    }

    func testAnActionStaysWithTheBookItWasStartedOn() async throws {
        let vm = try await loaded("neuromancer")
        let neuromancer = try XCTUnwrap(vm.requestedID)
        let dune = try XCTUnwrap(try ffi.queryBooks(BookQuery(text: "dune")).books.first?.id)
        vm.loadBook(id: dune)  // The user selects another book before the action runs.
        try await vm.changeStatus(bookID: neuromancer, to: .reading)
        try await waitFor(vm) { $0.current?.book.id == dune }
        XCTAssertEqual(try ffi.getBook(id: neuromancer).status, .reading)
        XCTAssertEqual(try ffi.getBook(id: dune).status, .read, "untouched")
        XCTAssertEqual(vm.book?.status, .read, "Dune stays on screen")
    }

    func testDatesAreUTCDays() {
        var parts = DateComponents()
        (parts.year, parts.month, parts.day, parts.hour) = (2025, 12, 31, 23)
        let lateUTC = ReadingDates.calendar.date(from: parts)!
        let noon = ReadingDates.noonUTC(lateUTC)
        XCTAssertEqual(ReadingDates.calendar.component(.hour, from: noon), 12)
        XCTAssertEqual(ReadingDates.calendar.component(.day, from: noon), 31)
        XCTAssertNil(ReadingDates.instant(Date()), "today means now")
        XCTAssertEqual(ReadingDates.dayText("2025-12-31T20:00:00Z"), ReadingDates.dayText("2025-12-31T01:00:00Z"))
    }
}
