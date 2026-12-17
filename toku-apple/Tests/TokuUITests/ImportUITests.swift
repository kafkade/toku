import XCTest

/// Goodreads import (R-03) on iPhone and Mac: choose a CSV, preview, import, and import again.
/// The system file picker is replaced by a file the test hands the app (`TOKU_IMPORT_CSV`,
/// Debug builds only); everything after it — staging, preview, import, refresh — is the
/// app's own. Picking a real export through Files or Finder is checked by hand.
final class ImportUITests: TokuUITestCase {
    override func tearDownWithError() throws {
        app?.terminate()
    }

    private func launch(csv: Data, fixture: String?) {
        // The app accepts fixture-sized files (the launch environment is limited).
        XCTAssertLessThanOrEqual(csv.count, 256_000)
        makeApp(
            "import", fixture: fixture, stub: "fixture",
            environment: ["TOKU_IMPORT_CSV": csv.base64EncodedString()])
        app.launch()
    }

    /// The importer's fixture: 8 books, all new to an empty library.
    private var fixtureCSV: Data {
        get throws {
            let url = try XCTUnwrap(
                Bundle(for: ImportUITests.self).url(forResource: "export", withExtension: "csv"))
            return try Data(contentsOf: url)
        }
    }

    /// From an empty library: preview shows 8 new books, importing adds them, and importing
    /// the same file again finds nothing new and adds nothing.
    @MainActor
    func testPreviewImportAndImportAgain() throws {
        launch(csv: try fixtureCSV, fixture: nil)
        try openLibrary()
        let start = inWindow("library.firstRun.import")
        try waitForHittable(start)
        open(start)

        try choose()
        try waitFor(preview("import.preview.new", 8))
        try waitFor(preview("import.preview.skipped", 0))
        try commit()
        try waitFor(allInWindow("import.finished").matching(showing("Imported 8 books")).firstMatch)
        open(inWindow("import.done"))

        try openLibrary()
        try waitForLibrary(count: "8 books")
        try waitFor(element("book.Dune"))

        // The same file again: nothing new, nothing to import.
        try openImport()
        try choose()
        try waitFor(inWindow("import.nothingNew"))
        try waitFor(preview("import.preview.skipped", 8))
        XCTAssertFalse(inWindow("import.commit").exists)
        try openLibrary()
        try waitForLibrary(count: "8 books")
    }

    /// A book added by ISBN is recognized when the Goodreads export has it: not imported twice.
    @MainActor
    func testABookAddedByISBNIsRecognized() throws {
        let csv = """
            Book Id,Title,Author,ISBN,ISBN13,My Rating,Exclusive Shelf,Bookshelves
            500,Cabal,Clive Barker,,="9780002235730",4,read,horror
            501,A New Arrival,Some Author,,,0,to-read,

            """
        launch(csv: Data(csv.utf8), fixture: nil)
        try openLibrary()

        // Add Cabal by its ISBN (Open Library answers from canned data).
        try startAdding()
        try typeISBN("9780002235730")
        try waitFor(inWindow("add.preview.title"))
        open(inWindow("add.confirm"))
        try waitForAddScreenToClose()

        try openImport()
        try choose()
        try waitFor(preview("import.preview.new", 1))
        try waitFor(preview("import.preview.skipped", 1))
        try waitFor(inWindow("import.preview.linked"))
        try commit()
        try waitFor(allInWindow("import.finished").matching(showing("Imported 1 book")).firstMatch)
        open(inWindow("import.done"))

        try openLibrary()
        try waitForLibrary(count: "2 books")
        try waitFor(element("book.Cabal"))
        try waitFor(element("book.A New Arrival"))
    }

    /// A Goodreads read date becomes a finished reading with no start (#293, ADR-018): the
    /// book's history shows only its finish day.
    @MainActor
    func testImportedReadShowsWithoutStartDate() throws {
        let csv = """
            Book Id,Title,Author,ISBN,ISBN13,My Rating,Date Read,Exclusive Shelf
            600,Imported History,Some Author,,,4,2024/03/15,read

            """
        launch(csv: Data(csv.utf8), fixture: nil)
        try openLibrary()
        let start = inWindow("library.firstRun.import")
        try waitForHittable(start)
        open(start)
        try choose()
        try waitFor(preview("import.preview.new", 1))
        try commit()
        try waitFor(allInWindow("import.finished").matching(showing("Imported 1 book")).firstMatch)
        open(inWindow("import.done"))

        try openLibrary()
        let book = element("book.Imported History")
        try waitFor(book)
        open(book)
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(book) }
        #endif
        try waitFor(
            app.descendants(matching: .any).matching(identifier: "history.session").matching(
                NSPredicate(
                    format: "label CONTAINS %@ OR value CONTAINS %@", "Read – Mar 15, 2024",
                    "Read – Mar 15, 2024")
            ).firstMatch)
    }

    /// What a Goodreads import brings beyond reads shows read-only in book detail (#330): the
    /// publisher, the review and notes with their line breaks, and a read count over one. A
    /// book without them shows none of it, with no empty placeholders.
    @MainActor
    func testImportedReviewNotesPublisherAndReadCountShowInDetail() throws {
        let csv = """
            Book Id,Title,Author,ISBN,ISBN13,My Rating,Publisher,Date Read,Exclusive Shelf,My Review,Private Notes,Read Count
            610,Annotated Book,Some Author,,,4,Penguin Classics,2024/03/15,read,First line.<br/>Second line.,"Lent to Sam.
            Back in June.",3
            611,Plain Book,Some Author,,,4,,2024/04/02,read,,,1

            """
        launch(csv: Data(csv.utf8), fixture: nil)
        try openLibrary()
        let start = inWindow("library.firstRun.import")
        try waitForHittable(start)
        open(start)
        try choose()
        try waitFor(preview("import.preview.new", 2))
        try commit()
        try waitFor(allInWindow("import.finished").matching(showing("Imported 2 books")).firstMatch)
        open(inWindow("import.done"))

        try openLibrary()
        try openBook("Annotated Book")
        try waitFor(app.staticTexts.matching(showing("Penguin Classics")).firstMatch)
        let review = element("detail.reviewText")
        scrollTo(review)
        XCTAssertTrue(
            [review.label, review.value as? String].contains("First line.\nSecond line."),
            "the review keeps its line break: \(review.label)")
        // Both lines get their height (the accessibility audit misreads this text as clipped).
        let publisher = app.staticTexts.matching(showing("Penguin Classics")).firstMatch
        XCTAssertGreaterThan(
            review.frame.height, publisher.frame.height * 1.8, "the review shows both lines")
        let note = element("detail.note")
        try waitFor(note)
        XCTAssertTrue(
            [note.label, note.value as? String].contains("Lent to Sam.\nBack in June."),
            "the note keeps its line break: \(note.label)")
        let readCount = element("detail.readCount")
        scrollTo(readCount)
        try waitFor(readCount)
        XCTAssertTrue(
            [readCount.label, readCount.value as? String].contains("Read 3 times (Goodreads)"))

        try openLibrary()
        try openBook("Plain Book")
        try waitFor(element("detail.history"))
        for id in ["detail.review", "detail.notes", "detail.readCount"] {
            XCTAssertFalse(element(id).exists, "\(id) has nothing to show")
        }
        XCTAssertFalse(app.staticTexts.matching(showing("Publisher")).firstMatch.exists)
    }

    @MainActor
    private func openBook(_ title: String) throws {
        let book = element("book.\(title)")
        try waitFor(book)
        open(book)
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(book) }
        #endif
        try waitFor(element("detail.title"))
    }

    /// Swipe the detail screen until `element` is on screen (iPhone; the Mac pane is tall).
    @MainActor
    private func scrollTo(_ element: XCUIElement) {
        #if os(iOS)
        for _ in 0..<8 where !element.isHittable { app.swipeUp() }
        #endif
    }

    /// A re-import fills in what a book in the library is missing (#293): the preview counts it
    /// separately from new and unchanged books. One file does both here: its second row is the
    /// same Goodreads book, now with a read date.
    @MainActor
    func testGoodreadsPreviewShowsUpdatedBooks() throws {
        let csv = """
            Book Id,Title,Author,ISBN,ISBN13,My Rating,Date Read,Exclusive Shelf
            700,Filled In Later,Some Author,,,4,,read
            700,Filled In Later,Some Author,,,4,2024/03/15,read

            """
        launch(csv: Data(csv.utf8), fixture: nil)
        try openLibrary()
        let start = inWindow("library.firstRun.import")
        try waitForHittable(start)
        open(start)
        try choose()
        try waitFor(preview("import.preview.new", 1))
        try waitFor(preview("import.preview.updated", 1))
        try waitFor(preview("import.preview.skipped", 0))
        try commit()
        try waitFor(
            allInWindow("import.finished").matching(showing("Imported 1 book")).firstMatch)
    }

    // MARK: - Helpers

    /// The import screen from anywhere: More (iPhone) or the sidebar (Mac).
    @MainActor
    private func openImport() throws {
        #if os(iOS)
        app.tabBars.buttons["More"].tap()
        let entry = app.descendants(matching: .any)["more.import"].firstMatch
        try waitFor(entry)
        entry.tap()
        #else
        let entry = app.descendants(matching: .any)["sidebar.import"].firstMatch
        try waitFor(entry)
        entry.click()
        #endif
    }

    /// "Choose CSV File…", which picks the test's file in Debug builds.
    @MainActor
    private func choose() throws {
        let button = inWindow("import.choose")
        try waitForHittable(button)
        open(button)
    }

    @MainActor
    private func commit() throws {
        let button = inWindow("import.commit")
        try waitFor(button)
        #if os(iOS)
        // Below the preview card: bring it on screen.
        for _ in 0..<5 where !button.isHittable { app.swipeUp() }
        #endif
        try waitForHittable(button)
        open(button)
    }

    /// A preview count row showing `count` (its text is the label on iOS, the value on the Mac).
    private func preview(_ identifier: String, _ count: Int) -> XCUIElement {
        allInWindow(identifier).matching(
            NSPredicate(format: "label ENDSWITH %@ OR value ENDSWITH %@", " \(count)", " \(count)")
        ).firstMatch
    }
}
