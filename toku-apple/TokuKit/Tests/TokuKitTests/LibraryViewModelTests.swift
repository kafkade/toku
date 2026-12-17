import Foundation
import XCTest
@testable import TokuKit

/// The library, detail, and stats view models over the shared demo fixture (R-07, R-10).
/// Numbers are documented in `crates/toku-db/src/fixtures.rs`.
@MainActor
final class LibraryViewModelTests: XCTestCase {
    private var dir: URL!
    private var ffi: TokuFFI!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-library-\(UUID().uuidString)")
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

    private func settle(
        _ vm: LibraryViewModel, _ description: String, timeout: TimeInterval = 10,
        until condition: () -> Bool
    ) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while vm.isLoading || vm.isLoadingMore || !condition() {
            if Date() > deadline { return XCTFail("timed out waiting for \(description)") }
            try await Task.sleep(for: .milliseconds(20))
        }
    }

    private func titles(_ vm: LibraryViewModel) -> [String] { vm.books.map(\.title) }

    func testPagesThroughTheLibrary() async throws {
        let vm = LibraryViewModel(ffi: ffi)
        vm.loadBooks()
        try await settle(vm, "first page") { vm.hasLoaded }
        XCTAssertEqual(vm.total, 129)
        XCTAssertEqual(vm.books.count, LibraryViewModel.pageSize)
        XCTAssertTrue(vm.canLoadMore)
        XCTAssertFalse(titles(vm).contains("The Art of War"))

        vm.loadMore()
        vm.loadMore()  // A second request for the same page is ignored.
        try await settle(vm, "second page") { vm.books.count == 129 }
        XCTAssertFalse(vm.canLoadMore)
        XCTAssertEqual(titles(vm).last, "The Art of War")
        XCTAssertEqual(Set(vm.books.map(\.id)).count, 129)
    }

    func testFiltersAndSearch() async throws {
        let vm = LibraryViewModel(ffi: ffi)
        vm.searchDebounce = .milliseconds(10)
        vm.loadBooks()
        try await settle(vm, "filters") { !vm.tags.isEmpty && !vm.shelves.isEmpty }

        vm.statusFilter = .read
        try await settle(vm, "read") { vm.total == 3 }
        XCTAssertEqual(titles(vm), ["Dune", "Gödel's Proof", "Imported Classic"])

        vm.statusFilter = nil
        vm.tagFilter = try XCTUnwrap(vm.tags.first { $0.name == "dark" && $0.tagType == "mood" })
        try await settle(vm, "mood tag") { vm.total == 1 }
        XCTAssertEqual(titles(vm), ["Dune"])

        vm.tagFilter = nil
        vm.shelfFilter = try XCTUnwrap(vm.shelves.first { $0.name == "Long reads" })
        try await settle(vm, "smart shelf") { vm.total == 2 }
        XCTAssertEqual(titles(vm), ["Dune", "Project Hail Mary"])

        vm.shelfFilter = nil
        vm.searchText = "gibson"
        try await settle(vm, "author search") { vm.total == 1 }
        XCTAssertEqual(titles(vm), ["Neuromancer"])
        XCTAssertTrue(vm.textApplied)

        vm.statusFilter = .read
        try await settle(vm, "no results") { vm.hasLoaded && vm.total == 0 }
        XCTAssertTrue(vm.hasNoResults)
        XCTAssertFalse(vm.isLibraryEmpty)

        vm.clearFilters()
        try await settle(vm, "cleared") { vm.total == 129 }
    }

    func testOnlyTheLatestQueryIsShown() async throws {
        let vm = LibraryViewModel(ffi: ffi)
        vm.searchDebounce = .milliseconds(10)
        vm.loadBooks()
        vm.statusFilter = .read
        vm.statusFilter = .abandoned
        vm.searchText = "art"
        try await settle(vm, "latest") { vm.hasLoaded && vm.total == 1 }
        try await Task.sleep(for: .milliseconds(200))
        XCTAssertEqual(titles(vm), ["The Art of War"])
        XCTAssertEqual(vm.books.first?.status, .abandoned)
    }

    func testNoNextPageOfTheOldSearchWhileNewInputWaits() async throws {
        let vm = LibraryViewModel(ffi: ffi)
        vm.loadBooks()
        try await settle(vm, "first page") { vm.hasLoaded }
        XCTAssertTrue(vm.canLoadMore)

        vm.searchDebounce = .milliseconds(300)
        vm.searchText = "omens"
        vm.loadMore()  // Typing hasn't produced a first page yet: nothing to continue.
        XCTAssertFalse(vm.isLoadingMore)
        try await settle(vm, "new search") { vm.total == 1 }
        XCTAssertEqual(titles(vm), ["Good Omens"])
    }

    func testPunctuationOnlySearchKeepsTheFirstRunState() async throws {
        let emptyFFI = try TokuFFI(path: dir.appendingPathComponent("empty2.db").path)
        defer { emptyFFI.close() }
        let vm = LibraryViewModel(ffi: emptyFFI)
        vm.searchDebounce = .milliseconds(10)
        vm.searchText = " -- "
        try await settle(vm, "punctuation") { vm.hasLoaded }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(vm.textApplied)
        XCTAssertTrue(vm.isLibraryEmpty)
        XCTAssertFalse(vm.hasNoResults)
    }

    func testTagIdentityIgnoresCounts() {
        XCTAssertEqual(Tag(name: "dark", tagType: "mood", count: 1), Tag(name: "dark", tagType: "mood", count: 5))
        XCTAssertNotEqual(Tag(name: "dark", tagType: "mood"), Tag(name: "dark", tagType: "general"))
    }

    func testStatsForAnotherScopeAreNeverShownUnderThisOne() async throws {
        let vm = StatsViewModel(ffi: ffi)
        vm.loadStats()
        let deadline = Date().addingTimeInterval(10)
        while vm.stats == nil && Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        XCTAssertNotNil(vm.stats)
        vm.scope = .allTime
        XCTAssertNil(vm.stats, "this year's numbers aren't shown as all time")
    }

    func testSortsByAnyColumn() async throws {
        let vm = LibraryViewModel(ffi: ffi)
        vm.setSort(.pages, descending: true)
        try await settle(vm, "pages") { vm.hasLoaded }
        XCTAssertEqual(Array(titles(vm).prefix(2)), ["Dune", "Project Hail Mary"])
    }

    func testAnEmptyLibraryIsTheFirstRunState() async throws {
        let emptyFFI = try TokuFFI(path: dir.appendingPathComponent("empty.db").path)
        defer { emptyFFI.close() }
        let vm = LibraryViewModel(ffi: emptyFFI)
        vm.loadBooks()
        try await settle(vm, "empty") { vm.hasLoaded }
        XCTAssertTrue(vm.isLibraryEmpty)
        XCTAssertFalse(vm.hasNoResults)
    }

    func testAbandonedStatusRoundTrips() async throws {
        let page = try ffi.queryBooks(BookQuery(text: "neuromancer"))
        let id = try XCTUnwrap(page.books.first?.id)
        // Want to Read can't be abandoned directly (reading state machine): start first.
        XCTAssertThrowsError(try ffi.updateBookStatus(id: id, status: .abandoned)) {
            guard case TokuError.invalid = $0 else { return XCTFail("\($0)") }
        }
        try ffi.startReading(id: id)
        try ffi.updateBookStatus(id: id, status: .abandoned)
        XCTAssertEqual(try ffi.getBook(id: id).status, .abandoned)
        XCTAssertNoThrow(try ffi.listBooks())
    }

    func testDetailHasIdentifiersTagsShelvesAndHistory() async throws {
        let dune = try XCTUnwrap(try ffi.queryBooks(BookQuery(text: "dune")).books.first)
        let vm = BookDetailViewModel(ffi: ffi)
        vm.loadBook(id: dune.id)
        let deadline = Date().addingTimeInterval(10)
        while vm.detail == nil && Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        let detail = try XCTUnwrap(vm.detail)
        XCTAssertEqual(detail.isbns, ["9780441172719"])
        XCTAssertEqual(detail.goodreadsId, "3")
        XCTAssertEqual(detail.shelves, ["Favorites"])
        XCTAssertEqual(detail.tags.map(\.displayName), ["sci-fi", "dark (mood)"])
        XCTAssertEqual(detail.sessions.count, 2)
        XCTAssertEqual(detail.sessions.last?.notes, "Still great.")
        XCTAssertEqual(detail.description, "A desert planet, a noble family, and the spice.")

        let hailMary = try XCTUnwrap(try ffi.queryBooks(BookQuery(text: "hail")).books.first)
        let progress = try ffi.getBookDetail(id: hailMary.id).recentProgress
        XCTAssertEqual(progress.map(\.value), [250, 120])
        XCTAssertEqual(progress.first?.progressType, .page)
        XCTAssertNil(detail.publisher)
        XCTAssertNil(detail.readCount)
        XCTAssertNil(detail.review)
        XCTAssertEqual(detail.notes, [])

        // What a Goodreads import brings beyond reads (#330).
        let classic = try XCTUnwrap(
            try ffi.queryBooks(BookQuery(text: "imported classic")).books.first)
        let imported = try ffi.getBookDetail(id: classic.id)
        XCTAssertEqual(imported.publisher, "Penguin Classics")
        XCTAssertEqual(imported.readCount, 3)
        XCTAssertEqual(
            imported.review, "A slow start, then impossible to put down.\nThe ending still surprises me.")
        XCTAssertEqual(
            imported.notes.map(\.content),
            ["Reread for the book club.\nChapter 12 is the best part.", "Lent to Sam in 2019."])
    }

    func testStatsMatchTheEngineForThisYearAndAllTime() async throws {
        let vm = StatsViewModel(ffi: ffi)
        let year = StatsViewModel.currentYear
        XCTAssertEqual(vm.scope, .year(year))
        vm.loadStats()
        var deadline = Date().addingTimeInterval(10)
        while vm.stats == nil && Date() < deadline { try await Task.sleep(for: .milliseconds(20)) }
        let thisYear = try XCTUnwrap(vm.stats)
        XCTAssertEqual(thisYear.periodFinishes, 2)
        XCTAssertEqual(thisYear.periodFinishedPages, 1792)
        XCTAssertEqual(
            thisYear.months(of: year).map(\.count), [1, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0])

        vm.scope = .allTime
        deadline = Date().addingTimeInterval(10)
        while (vm.stats?.periodFinishes != 3 || vm.isLoading) && Date() < deadline {
            try await Task.sleep(for: .milliseconds(20))
        }
        let allTime = try XCTUnwrap(vm.stats)
        XCTAssertEqual(allTime.booksRead, 3)
        XCTAssertEqual(allTime.totalPagesRead, 1325)
        XCTAssertEqual(allTime.periodFinishes, 3)
        XCTAssertEqual(allTime.periodFinishedPages, 1921)
        XCTAssertEqual(allTime.totalBooks, 129)
    }
}
