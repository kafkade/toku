import XCTest

/// Covers (R-06) over the demo fixture with stubbed downloads (`TOKU_METADATA_STUB`, Debug
/// builds only): Dune and Cabal have covers, other books don't. Debug builds expose whether a
/// cover image is shown: a book cell's value is "cover", and `detail.cover` /
/// `add.preview.cover` have the value "image" or "placeholder".
final class CoversUITests: TokuUITestCase {
    private func launch(stub: String, fixture: String = "demo", pinLayout: Bool = true) {
        makeApp("covers", fixture: fixture, stub: stub, pinLayout: pinLayout)
        app.launch()
    }

    override func tearDownWithError() throws {
        app?.terminate()
    }

    @MainActor
    func testGridListAndDetailShowCovers() throws {
        launch(stub: "fixture", pinLayout: false)
        try openLibrary()
        #if os(macOS)
        // The table's title cell shows a small cover too.
        try waitForValue(element("book.Dune"), "cover")
        open(element("sidebar.grid"))
        #endif
        try waitFor(element("book.Dune"))
        try waitForValue(element("book.Dune"), "cover")

        #if os(iOS)
        // Both layouts show covers: switch from whichever was saved to the other.
        let other = element("library.grid").exists ? "library.list" : "library.grid"
        app.buttons["library.layout"].tap()
        try waitFor(element(other))
        try waitForValue(element("book.Dune"), "cover")
        #endif

        open(element("book.Dune"))
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(element("book.Dune")) }
        #endif
        try waitForValue(element("detail.cover"), "image")
    }

    @MainActor
    func testABookWithoutACoverKeepsItsPlaceholder() throws {
        launch(stub: "fixture")
        try openLibrary()
        try waitFor(element("book.Dune"))
        open(element("book.Dune"))
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(element("book.Dune")) }
        #endif
        try waitForValue(element("detail.cover"), "image")
        #if os(iOS)
        app.tabBars.buttons["Library"].tap()
        #endif
        try search("gibson")
        // Wait for the filtered list, not just the row: Neuromancer is also in the unfiltered
        // list, and clicking it while the table reloads can be lost.
        try waitFor(countLabel("1 book"))
        open(element("book.Neuromancer"))
        let title = app.descendants(matching: .any).matching(identifier: "detail.title")
            .matching(showing("Neuromancer")).firstMatch
        #if os(macOS)
        // Focus was in the toolbar search field: AppKit can use the first click on the table
        // only to make it first responder (CI showed the table focused, the row not selected).
        if !title.waitForExistence(timeout: 5) { open(element("book.Neuromancer")) }
        #endif
        try waitFor(title)
        sleep(2)  // Its cover state settles (the stub has none).
        try waitForValue(element("detail.cover"), "placeholder", timeout: 10)
    }

    /// Offline: placeholders and no dialogs.
    @MainActor
    func testOfflineShowsPlaceholdersWithoutDialogs() throws {
        launch(stub: "offline")
        try openLibrary()
        try waitFor(element("book.Dune"))
        open(element("book.Dune"))
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(element("book.Dune")) }
        #endif
        try waitFor(element("detail.cover"))
        sleep(2)
        try waitForValue(element("detail.cover"), "placeholder", timeout: 10)
        XCTAssertEqual(app.alerts.count, 0)
        XCTAssertEqual(app.sheets.count, 0)
    }

    /// R-04 and R-06: the preview shows the edition's cover, and the added book keeps it.
    @MainActor
    func testThePreviewCoverCarriesOverToTheAddedBook() throws {
        launch(stub: "fixture")
        try openLibrary()
        try waitFor(element("book.Dune"))
        #if os(iOS)
        let add = app.buttons["library.add"]
        try waitFor(add)
        add.tap()
        let typeISBN = element("scan.typeISBN")
        try waitFor(typeISBN)
        typeISBN.tap()
        #else
        app.typeKey("n", modifierFlags: .command)
        if !element("add.isbn").waitForExistence(timeout: 5) {
            app.windows.firstMatch.click()
            app.typeKey("n", modifierFlags: .command)
        }
        #endif
        let field = element("add.isbn")
        try waitFor(field)
        open(field)
        try typeExactly("9780002235730", into: field)
        open(element("add.lookup"))
        try waitForValue(element("add.preview.cover"), "image")
        open(element("add.confirm"))
        try waitForGone(element("add.mode"))
        try waitFor(
            app.descendants(matching: .any).matching(identifier: "detail.title")
                .matching(showing("Cabal")).firstMatch)
        try waitForValue(element("detail.cover"), "image")
    }

    /// A 1,000-book library: the grid scrolls, covers appear on screen, nothing errors. (Frame
    /// timing is measured by hand, not on shared CI.)
    @MainActor
    func testALargeGridScrollsWithCovers() throws {
        launch(stub: "fixture", fixture: "large")
        try openLibrary()
        #if os(macOS)
        open(element("sidebar.grid"))
        #endif
        try waitFor(element("book.Large Book 0001"))
        try waitForValue(element("book.Large Book 0001"), "cover")
        // Scroll down to a fixed checkpoint on the second page (100 books per page).
        let checkpoint = element("book.Large Book 0120")
        #if os(macOS)
        let grid = app.scrollViews["library.grid"]
        try waitFor(grid)
        #endif
        for _ in 0..<40 where !checkpoint.exists {
            #if os(iOS)
            app.swipeUp(velocity: .fast)
            #else
            grid.scroll(byDeltaX: 0, deltaY: -600)
            #endif
        }
        try waitFor(checkpoint)
        try waitForValue(checkpoint, "cover")
        XCTAssertFalse(element("book.Large Book 0001").isHittable, "scrolled away from the top")
        XCTAssertEqual(app.alerts.count, 0)
    }

    #if os(iOS)
    /// Scroll hitches over the 1,000-book grid with covers. Run by hand (not a CI gate):
    /// `xcodebuild test … -only-testing:TokuUITests/CoversUITests/testLargeGridScrollPerformance
    /// TEST_RUNNER_TOKU_PERF=1`.
    @MainActor
    func testLargeGridScrollPerformance() throws {
        try XCTSkipUnless(
            ProcessInfo.processInfo.environment["TOKU_PERF"] == "1", "set TOKU_PERF=1 to measure")
        launch(stub: "fixture", fixture: "large")
        try openLibrary()
        try waitFor(element("book.Large Book 0001"))
        let options = XCTMeasureOptions()
        options.invocationOptions = [.manuallyStop]
        measure(metrics: [XCTOSSignpostMetric.scrollDecelerationMetric], options: options) {
            app.swipeUp(velocity: .fast)
            stopMeasuring()
            app.swipeUp(velocity: .fast)
        }
    }
    #endif

    // MARK: - Helpers

    @MainActor
    private func search(_ text: String) throws {
        let field = app.searchFields.firstMatch
        _ = field.waitForExistence(timeout: 10)
        #if os(iOS)
        if !field.isHittable { app.swipeDown() }
        field.tap()
        #else
        field.click()
        field.typeKey("a", modifierFlags: .command)
        #endif
        try typeExactly(text, into: field)
    }

    @MainActor
    private func waitForValue(
        _ element: XCUIElement, _ value: String, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        try waitFor(element, file: file, line: line)
        // A Mac exposes an element's state as its label, iOS as its value.
        let done = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "value == %@ OR label == %@", value, value),
            object: element)
        if XCTWaiter().wait(for: [done], timeout: timeout) == .completed { return }
        attachTree()
        XCTFail(
            "\(element) has value \(String(describing: element.value)), not \(value)",
            file: file, line: line)
        throw NSError(domain: "CoversUITests", code: 1)
    }
}
