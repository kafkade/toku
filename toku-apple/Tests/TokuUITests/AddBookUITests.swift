import XCTest

/// Adding books (R-04, R-05) over the demo fixture with stubbed Open Library answers
/// (`TOKU_METADATA_STUB`, Debug builds only; see `App/Shared/MetadataStub.swift`). Camera scans
/// need a physical iPhone and are checked by hand (#297).
final class AddBookUITests: TokuUITestCase {
    private func launch(stub: String) {
        continueAfterFailure = false
        app = XCUIApplication()
        app.launchEnvironment["TOKU_DATA_DIR"] = "toku-uitest-add-\(UUID().uuidString)"
        app.launchEnvironment["TOKU_FIXTURE"] = "demo"
        app.launchEnvironment["TOKU_METADATA_STUB"] = stub
        app.launch()
    }

    override func tearDownWithError() throws {
        app?.terminate()
    }

    /// R-04: an owned ISBN opens the library's copy; a new one shows a preview and is added with
    /// the chosen status. On the Mac, ⌘N opens the add screen from any section.
    @MainActor
    func testOwnedISBNOpensTheBookAndANewEditionIsAddedWithItsStatus() throws {
        launch(stub: "fixture")
        openLibrary()
        try waitFor(element("book.Dune"))

        // Dune's ISBN is in the library: it opens without a preview. On the Mac, while a search
        // hides it from the table and from another section (⌘N works anywhere).
        #if os(macOS)
        macSearch("gibson")
        try waitFor(countLabel("1 book"))
        open(element("sidebar.stats"))
        #endif
        try startAdding()
        try typeISBN("9780441172719")
        try waitForAddScreenToClose()
        try waitForDetail("Dune")

        // A new edition: preview, choose Reading, add. On iPhone, an ISBN-10 ending in X.
        #if os(iOS)
        app.tabBars.buttons["Library"].tap()  // Back to the library.
        let isbn = "080442957X"
        let title = "A Test of Ten Digits"
        #else
        let isbn = "978-0-00-223573-0"
        let title = "Cabal"
        #endif
        try startAdding()
        try typeISBN(isbn)
        try waitFor(addElement("add.preview.title"))
        try chooseSegment("add.status", "Reading")
        open(addElement("add.confirm"))
        try waitForAddScreenToClose()
        try waitForDetail(title)
        try waitFor(element("action.finish"))  // Reading: it can be finished.

        #if os(iOS)
        openLibrary()
        app.tabBars.buttons["Library"].tap()
        #else
        // The library reloaded with the search still hiding the new book; its detail stays.
        try waitFor(countLabel("1 book"))
        try waitForDetail(title)
        macSearch("")
        #endif
        try waitFor(countLabel("130 books"))
    }

    /// R-05: search by title or author and add the chosen edition.
    @MainActor
    func testSearchAndAddAnEdition() throws {
        launch(stub: "fixture")
        openLibrary()
        try waitFor(element("book.Dune"))
        try startAdding()
        try chooseSegment("add.mode", "Search")
        let query = addElement("add.query")
        try waitFor(query)
        open(query)
        #if os(iOS)
        query.typeText("cabal")
        #else
        query.typeText("barker")
        #endif
        open(addElement("add.search"))
        let result = addElement("add.result.Cabal")
        try waitFor(result)
        open(result)
        try waitFor(addElement("add.preview.title"))
        open(addElement("add.confirm"))
        try waitForAddScreenToClose()
        try waitForDetail("Cabal")
    }

    /// Offline: the lookup shows a message (no alert) and manual entry still adds the book.
    @MainActor
    func testOfflineLookupOffersManualEntryWhichWorks() throws {
        launch(stub: "offline")
        openLibrary()
        try waitFor(element("book.Dune"))
        try startAdding()
        try typeISBN("9780002235730")
        try waitFor(addElement("add.offline"))
        XCTAssertEqual(app.alerts.count, 0, "offline is not an error dialog")
        open(addElement("add.enterManually"))

        let isbnField = addElement("manual.isbn.0")
        try waitFor(isbnField)
        XCTAssertEqual(isbnField.value as? String, "9780002235730")
        try type("Offline Notebook", into: "manual.title")
        try type("Some Author", into: "manual.author.0")
        try type("123", into: "manual.pages")
        open(addElement("manual.save"))
        try waitForAddScreenToClose()
        try waitForDetail("Offline Notebook")
    }

    // MARK: - Helpers

    #if os(macOS)
    private func macSearch(_ text: String) {
        let field = app.searchFields.firstMatch
        _ = field.waitForExistence(timeout: 10)
        field.click()
        field.typeKey("a", modifierFlags: .command)
        if text.isEmpty {
            field.typeKey(.delete, modifierFlags: [])
        } else {
            field.typeText(text)
        }
    }
    #endif

    /// Elements of the add screen. On the Mac, only inside the window (and its sheet): a Mac
    /// with a Touch Bar mirrors some sheet controls there, and those can't be clicked.
    private func addElement(_ identifier: String) -> XCUIElement {
        #if os(macOS)
        app.windows.firstMatch.descendants(matching: .any)[identifier].firstMatch
        #else
        element(identifier)
        #endif
    }

    @MainActor
    private func startAdding() throws {
        #if os(iOS)
        let add = app.buttons["library.add"]
        try waitFor(add)
        add.tap()
        // No camera in the Simulator: the scanner offers typing the ISBN.
        let type = addElement("scan.typeISBN")
        try waitFor(type)
        type.tap()
        #else
        // ⌘N; if the window wasn't key yet (as on CI runners), activate it and press again.
        app.typeKey("n", modifierFlags: .command)
        if !addElement("add.mode").waitForExistence(timeout: 5) {
            app.windows.firstMatch.click()
            app.typeKey("n", modifierFlags: .command)
        }
        #endif
        try waitFor(addElement("add.mode"))
    }

    @MainActor
    private func typeISBN(_ isbn: String) throws {
        try chooseSegment("add.mode", "ISBN")
        try type(isbn, into: "add.isbn")
        open(addElement("add.lookup"))
    }

    @MainActor
    private func type(_ text: String, into identifier: String) throws {
        let field = addElement(identifier)
        try waitFor(field)
        open(field)
        field.typeText(text)
    }

    @MainActor
    private func chooseSegment(_ identifier: String, _ title: String) throws {
        #if os(iOS)
        let segment = app.segmentedControls[identifier].buttons[title]
        #else
        let segment = app.windows.firstMatch.radioGroups[identifier].radioButtons[title]
        #endif
        try waitFor(segment)
        open(segment)
    }

    @MainActor
    private func waitForAddScreenToClose() throws {
        try waitForGone(addElement("add.mode"))
    }

    /// The book screen shows `title`, on screen.
    @MainActor
    private func waitForDetail(_ title: String) throws {
        let detail = app.descendants(matching: .any).matching(identifier: "detail.title")
            .matching(showing(title)).firstMatch
        try waitFor(detail)
        XCTAssertTrue(detail.isHittable, "the book is on screen")
    }
}
