import Foundation
import XCTest
@testable import TokuKit

@MainActor
final class AddBookViewModelTests: XCTestCase {
    private var dir: URL!

    override func setUp() async throws {
        dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("tokukit-add-\(UUID().uuidString)")
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
    }

    override func tearDown() async throws {
        try? FileManager.default.removeItem(at: dir)
    }

    private func open(_ source: MetadataSource = .failing) throws -> TokuFFI {
        try TokuFFI(path: dir.appendingPathComponent("toku.db").path, metadataSource: source)
    }

    /// Wait until the view model leaves the lookup/saving states.
    private func settled(_ vm: AddBookViewModel, timeout: TimeInterval = 5) async throws {
        let deadline = Date().addingTimeInterval(timeout)
        while vm.isBusy {
            if Date() > deadline { return XCTFail("still busy: \(vm.phase)") }
            try await Task.sleep(nanoseconds: 10_000_000)
        }
    }

    func testAnOwnedISBNOpensTheExistingBook() async throws {
        let ffi = try open()
        let id = try ffi.addBook(NewBook(title: "Dune", isbns: ["9780441172719"])).bookID
        let vm = AddBookViewModel(ffi: ffi, mode: .isbn)
        vm.isbnText = "0441172717"
        vm.lookUpISBN()
        try await settled(vm)
        XCTAssertEqual(vm.outcome, .opened(bookID: id))
    }

    func testPreviewIsAddedWithTheChosenStatusAndFormat() async throws {
        let preview = try MetadataFixtures.preview()
        var source = MetadataSource.failing
        source.lookupISBN = { _, _ in preview }
        let ffi = try open(source)
        var changes = 0
        let vm = AddBookViewModel(ffi: ffi, mode: .isbn, onLibraryChanged: { changes += 1 })
        vm.isbnText = "978-0-441-17271-9"
        vm.lookUpISBN()
        try await settled(vm)
        guard case .preview(let shown, nil) = vm.phase else { return XCTFail("\(vm.phase)") }

        vm.status = .reading
        vm.format = .ebook
        vm.add(shown)
        vm.add(shown)  // A second tap while saving is ignored.
        try await settled(vm)
        guard case .added(let id) = vm.outcome else { return XCTFail("\(vm.phase)") }
        XCTAssertEqual(changes, 1)
        XCTAssertEqual(try ffi.listBooks().count, 1)
        let detail = try ffi.getBookDetail(id: id)
        XCTAssertEqual(detail.book.status, .reading)
        XCTAssertEqual(detail.book.format, .ebook)
        XCTAssertEqual(detail.book.pageCount, 535)
        XCTAssertEqual(
            detail.isbns, ["0441172660", "0441172717", "9780441172665", "9780441172719"])
        XCTAssertNotNil(detail.openSessionId, "Reading opens a reading")

        // Adding the same edition again opens the library's copy.
        let again = AddBookViewModel(ffi: ffi, mode: .isbn)
        again.add(shown)
        try await settled(again)
        XCTAssertEqual(again.outcome, .opened(bookID: id))
    }

    func testSearchResultsOpenOwnedEditionsAndPreviewOthers() async throws {
        let preview = try MetadataFixtures.preview()
        let hits = try JSONDecoder().decode(
            [MetadataSearchHit].self,
            from: Data(
                """
                [{"edition_key":"/books/OL22597282M","work_key":"/works/OL893414W","title":"Dune",
                  "subtitle":null,"authors":["Frank Herbert"],"language":"eng",
                  "isbns":["9780441172719"],"publishers":[],"publish_date":"1990",
                  "first_publish_year":1965,"edition_count":5,"cover_id":null,"cover_url":null},
                 {"edition_key":null,"work_key":"/works/OL2W","title":"Dune Messiah","subtitle":null,
                  "authors":["Frank Herbert"],"language":null,"isbns":["9780441172696"],
                  "publishers":[],"publish_date":null,"first_publish_year":1969,"edition_count":1,
                  "cover_id":null,"cover_url":null}]
                """.utf8))
        var source = MetadataSource.failing
        source.search = { _, _, _, _ in hits }
        source.lookupEdition = { key, _ in
            XCTAssertEqual(key, "/books/OL22597282M")
            return preview
        }
        let ffi = try open(source)
        let vm = AddBookViewModel(ffi: ffi, mode: .search)
        vm.query = "herbert"
        vm.search()
        try await settled(vm)
        guard case .results(let found) = vm.phase else { return XCTFail("\(vm.phase)") }
        XCTAssertEqual(found.count, 2)

        vm.choose(found[0])
        try await settled(vm)
        guard case .preview(let shown, nil) = vm.phase else { return XCTFail("\(vm.phase)") }
        XCTAssertEqual(shown.title, "Dune")

        // A hit without an edition is entered by hand, prefilled.
        vm.choose(found[1])
        XCTAssertEqual(vm.mode, .manual)
        XCTAssertEqual(vm.draft.title, "Dune Messiah")
        XCTAssertEqual(vm.draft.isbns, ["9780441172696"])
        XCTAssertFalse(vm.isEditingPreview)

        // Once owned, the same hit opens the book.
        let id = try ffi.addBook(NewBook(title: "Dune", isbns: ["9780441172719"])).bookID
        let next = AddBookViewModel(ffi: ffi, mode: .search)
        next.query = "dune"
        next.search()
        try await settled(next)
        guard case .results(let again) = next.phase else { return XCTFail("\(next.phase)") }
        next.choose(again[0])
        XCTAssertEqual(next.outcome, .opened(bookID: id))
    }

    func testOfflineLookupOffersManualEntryWhichSavesOffline() async throws {
        var source = MetadataSource.failing
        source.lookupISBN = { _, _ in throw TokuError.network("offline") }
        let ffi = try open(source)
        let vm = AddBookViewModel(ffi: ffi, mode: .isbn)
        vm.isbnText = "9780002235730"
        vm.lookUpISBN()
        try await settled(vm)
        guard case .failed(let failure) = vm.phase else { return XCTFail("\(vm.phase)") }
        XCTAssertEqual(failure.kind, .offline)
        XCTAssertTrue(failure.offersManualEntry)

        vm.enterManually(failure.prefill)
        XCTAssertEqual(vm.mode, .manual)
        XCTAssertEqual(vm.draft.isbns, ["9780002235730"])
        XCTAssertFalse(vm.draft.canSave)
        vm.draft.title = "Cabal"
        vm.draft.authors = ["Clive Barker"]
        vm.draft.pages = "377"
        vm.draft.status = .read
        vm.saveDraft()
        vm.saveDraft()  // Ignored while saving: one book.
        try await settled(vm)
        guard case .added(let id) = vm.outcome else { return XCTFail("\(vm.phase)") }
        XCTAssertEqual(try ffi.listBooks().count, 1)
        let detail = try ffi.getBookDetail(id: id)
        XCTAssertEqual(detail.book.authors, ["Clive Barker"])
        XCTAssertEqual(detail.book.pageCount, 377)
        XCTAssertEqual(detail.book.status, .read)
        XCTAssertEqual(detail.isbns, ["0002235730", "9780002235730"])
    }

    func testManualEntryErrorsAreShownOnTheForm() async throws {
        let ffi = try open()
        let vm = AddBookViewModel(ffi: ffi, mode: .manual)
        vm.draft.title = "X"
        vm.draft.pages = "many"
        vm.saveDraft()
        XCTAssertEqual(
            vm.saveError, "Pages must be a whole number from 0 to \(100_000.formatted()).")
        vm.draft.pages = ""
        vm.draft.isbns = ["123"]
        vm.saveDraft()
        try await settled(vm)
        XCTAssertNotNil(vm.saveError)
        XCTAssertNil(vm.outcome)
        XCTAssertEqual(try ffi.listBooks().count, 0)
    }

    func testEditingAPreviewRecordsOnlyRealChanges() throws {
        let base = try MetadataFixtures.preview(isbns: ["9780441172719", "9780002235730"]).newBook

        // Unchanged: nothing is marked as edited and every ISBN is kept.
        let unchanged = try ManualEntry(prefill: base).makeNewBook(base: base)
        XCTAssertEqual(unchanged.userEdited, [])
        XCTAssertEqual(unchanged.isbns, base.isbns)
        XCTAssertEqual(unchanged.source, .openLibrary)
        XCTAssertEqual(unchanged.openlibraryEditionKey, base.openlibraryEditionKey)

        var entry = ManualEntry(prefill: base)
        entry.pages = "600"
        entry.subtitle = ""
        entry.isbns[1] = "0-00-223573-0"
        entry.format = .audiobook
        entry.hours = "20"
        let edited = try entry.makeNewBook(base: base)
        XCTAssertEqual(
            edited.userEdited, ["duration_minutes", "format", "isbns", "page_count"])
        XCTAssertNil(edited.pageCount, "an audiobook has a length, not pages")
        XCTAssertEqual(edited.durationMinutes, 1200)
        XCTAssertEqual(edited.isbns, ["9780441172719", "0-00-223573-0"])

        var cleared = ManualEntry(prefill: base)
        cleared.isbns = ["", " "]
        cleared.authors = [""]
        let none = try cleared.makeNewBook(base: base)
        XCTAssertEqual(none.isbns, [])
        XCTAssertEqual(none.userEdited, ["authors", "isbns"])
    }

    /// A source whose ISBN lookup blocks until released, reporting when it started and ended.
    private func stalledSource(
        _ preview: MetadataPreview, started: XCTestExpectation, returned: XCTestExpectation,
        release: DispatchSemaphore
    ) -> MetadataSource {
        var source = MetadataSource.failing
        source.lookupISBN = { _, _ in
            started.fulfill()
            _ = release.wait(timeout: .now() + 10)
            returned.fulfill()
            return preview
        }
        return source
    }

    func testChangingModeDiscardsALateResult() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "started")
        let returned = expectation(description: "returned")
        let source = stalledSource(
            try MetadataFixtures.preview(), started: started, returned: returned, release: release)
        let vm = AddBookViewModel(ffi: try open(source), mode: .isbn)
        vm.isbnText = "9780441172719"
        vm.lookUpISBN()
        await fulfillment(of: [started], timeout: 5)
        vm.mode = .search  // Switching modes cancels the lookup.
        XCTAssertEqual(vm.phase, .idle)
        release.signal()
        await fulfillment(of: [returned], timeout: 5)
        try await Task.sleep(nanoseconds: 100_000_000)  // Let the late result reach the main actor.
        XCTAssertEqual(vm.phase, .idle)
    }

    func testEditingTheISBNDropsTheLookupForTheOldOne() async throws {
        let release = DispatchSemaphore(value: 0)
        let started = expectation(description: "started")
        let returned = expectation(description: "returned")
        let preview = try MetadataFixtures.preview()
        let vm = AddBookViewModel(
            ffi: try open(
                stalledSource(preview, started: started, returned: returned, release: release)),
            mode: .isbn)
        vm.isbnText = "9780441172719"
        vm.lookUpISBN()
        await fulfillment(of: [started], timeout: 5)
        vm.isbnText = "9780002235730"  // Edited while the lookup runs.
        XCTAssertEqual(vm.phase, .idle)
        release.signal()
        await fulfillment(of: [returned], timeout: 5)
        try await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(vm.phase, .idle, "the old ISBN's edition is not shown")
    }

    func testEditingTheTextAfterAPreviewDropsIt() async throws {
        let preview = try MetadataFixtures.preview()
        var source = MetadataSource.failing
        source.lookupISBN = { _, _ in preview }
        let vm = AddBookViewModel(ffi: try open(source), mode: .isbn)
        vm.isbnText = "9780441172719"
        vm.lookUpISBN()
        try await settled(vm)
        guard case .preview = vm.phase else { return XCTFail("\(vm.phase)") }
        vm.isbnText = "978044117271"
        XCTAssertEqual(vm.phase, .idle)
    }

    func testAFailedSaveDoesNotBringBackAPreviewForOtherInput() async throws {
        let preview = try MetadataFixtures.preview()
        var source = MetadataSource.failing
        source.lookupISBN = { _, _ in preview }
        let ffi = try open(source)
        let vm = AddBookViewModel(ffi: ffi, mode: .isbn)
        vm.isbnText = "9780441172719"
        vm.lookUpISBN()
        try await settled(vm)
        guard case .preview(let shown, _) = vm.phase else { return XCTFail("\(vm.phase)") }

        ffi.close()  // The save will fail.
        vm.add(shown)
        vm.isbnText = "9780002235730"  // Edited while saving.
        try await settled(vm)
        XCTAssertEqual(vm.phase, .idle)
        XCTAssertNotNil(vm.saveError)

        // Unchanged input: the preview comes back with the error.
        let otherFFI = try open(source)
        let other = AddBookViewModel(ffi: otherFFI, mode: .isbn)
        other.isbnText = "9780441172719"
        other.lookUpISBN()
        try await settled(other)
        guard case .preview(let again, _) = other.phase else { return XCTFail("\(other.phase)") }
        otherFFI.close()
        other.add(again)
        try await settled(other)
        XCTAssertEqual(other.phase, .preview(again, existingBookID: nil))
        XCTAssertNotNil(other.saveError)
    }

    func testASaveIsReportedUntilItFinishesEvenIfTheScreenIsGone() async throws {
        let ffi = try open()
        var events: [String] = []
        var vm: AddBookViewModel? = AddBookViewModel(ffi: ffi, mode: .manual)
        vm?.onSaveStarted = {
            events.append("started")
            return { events.append("finished") }
        }
        vm?.draft.title = "Kept"
        vm?.saveDraft()
        XCTAssertEqual(events, ["started"])
        vm = nil  // The screen went away mid-save.
        let deadline = Date().addingTimeInterval(5)
        while events.count < 2 && Date() < deadline {
            try await Task.sleep(nanoseconds: 10_000_000)
        }
        XCTAssertEqual(events, ["started", "finished"])
        XCTAssertEqual(try ffi.listBooks().map(\.title), ["Kept"])
    }

    func testLengthsAndPagesAreBounded() throws {
        var entry = ManualEntry()
        entry.title = "Long"
        entry.format = .audiobook
        entry.hours = "9223372036854775807"
        XCTAssertThrowsError(try entry.makeNewBook())
        entry.hours = "-2"
        entry.minutes = "200"
        XCTAssertThrowsError(try entry.makeNewBook(), "no negative parts")
        entry.hours = "2"
        entry.minutes = "5"
        XCTAssertEqual(try entry.makeNewBook().durationMinutes, 125)
        entry.format = .physical
        entry.pages = "100001"
        XCTAssertThrowsError(try entry.makeNewBook())
    }

    func testOnlyBookBarcodesAreLookedUp() {
        for code in ["9780441172719", "9791034730193"] {
            XCTAssertTrue(AddBookViewModel.isBookBarcode(code), code)
        }
        for code in ["9790000000001", "9780441172710", "4006381333931", "978044117271", "0441172717"] {
            XCTAssertFalse(AddBookViewModel.isBookBarcode(code), code)
        }
    }
}
