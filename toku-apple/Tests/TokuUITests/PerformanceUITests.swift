import XCTest

/// N-06 responsiveness on the performance library (#279): 5,000 books and 50,000 progress
/// entries (`TOKU_FIXTURE=perf`). Each test repeats one action and measures the app's own
/// signposts (`com.kafkade.toku` / `performance`, see `Performance.swift` in TokuKit) from the
/// action to the state it produces: rows on screen, the book's detail, statistics. XCUITest's own
/// time (taps, waits) is outside those intervals. Run by hand, not a CI gate:
///
///     xcodebuild test … -only-testing:TokuUITests/PerformanceUITests TEST_RUNNER_TOKU_PERF=1
///
/// Results are recorded in `docs/validations/performance-accessibility-baseline.md`.
final class PerformanceUITests: TokuUITestCase {
    private static let allBooks = "5000 books"

    override func setUpWithError() throws {
        try XCTSkipUnless(
            ProcessInfo.processInfo.environment["TOKU_PERF"] == "1", "set TOKU_PERF=1 to measure")
        makeApp("perf", fixture: "perf")
    }

    /// Launch on a new performance library (seeded outside every measurement).
    @MainActor
    private func start() throws {
        app.launch()
        try openLibrary()
        try waitForLibrary(count: Self.allBooks, timeout: 60)
    }

    override func tearDownWithError() throws {
        app?.terminate()
    }

    /// A status filter: query → first row of the new list on screen.
    @MainActor
    func testFilterByStatus() throws {
        try start()
        measure(metrics: libraryMetrics, options: manualStop) {
            filter("Reading", "reading")
            Thread.sleep(forTimeInterval: 2)  // Unobserved (see testSortByAuthor).
            stopMeasuring()
            XCTAssertTrue(countChanges(from: Self.allBooks))
            filter("Reading", "reading", clear: true)
            XCTAssertTrue(countLabel(Self.allBooks).waitForExistence(timeout: 10))
        }
    }

    /// Sorting the whole library by author (the slowest sort in the core).
    @MainActor
    func testSortByAuthor() throws {
        try start()
        measure(metrics: libraryMetrics, options: manualStop) {
            let leading = firstRow(startingWith: "book.Perf Book").identifier
            sort(by: "Author")
            // Don't query the app while it works: on the Mac each accessibility query snapshots
            // the table on the app's main thread and would delay the interval being measured.
            Thread.sleep(forTimeInterval: 2)
            stopMeasuring()
            // The leading row is a different book once sorted by author.
            XCTAssertTrue(poll(timeout: 10) {
                firstRow(startingWith: "book.Perf Book").identifier != leading
            })
            sort(by: "Title")
            XCTAssertTrue(firstRow(startingWith: "book.Perf Book 0001").waitForExistence(timeout: 10))
        }
    }

    /// Search: the query and the first matching row (the typing debounce comes before it and
    /// is reported separately).
    @MainActor
    func testSearch() throws {
        try start()
        measure(metrics: libraryMetrics, options: manualStop) {
            search("river")
            Thread.sleep(forTimeInterval: 2)  // Unobserved (see testSortByAuthor).
            stopMeasuring()
            XCTAssertTrue(countChanges(from: Self.allBooks))
            clearSearch()
            XCTAssertTrue(countLabel(Self.allBooks).waitForExistence(timeout: 10))
        }
    }

    /// Opening a book: detail loaded (description, history, up to 200 progress entries).
    @MainActor
    func testOpenBookDetail() throws {
        try start()
        filter("Read", "read")
        XCTAssertTrue(countChanges(from: Self.allBooks))
        let rows = app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'book.Perf Book'"))
        var index = 0
        measure(metrics: [metric("Book Detail")], options: manualStop) {
            let row = rows.element(boundBy: index % 5)
            index += 1
            open(row)
            XCTAssertTrue(element("detail.title").waitForExistence(timeout: 10))
            stopMeasuring()
            #if os(iOS)
            app.navigationBars.buttons.firstMatch.tap()
            XCTAssertTrue(element("library.add").waitForExistence(timeout: 10))
            #endif
        }
    }

    /// Statistics for all time and this year, computed over the whole history.
    @MainActor
    func testStatistics() throws {
        try start()
        #if os(iOS)
        app.tabBars.buttons["Stats"].tap()
        #else
        app.descendants(matching: .any)["sidebar.stats"].firstMatch.click()
        #endif
        XCTAssertTrue(element("stats.periodFinishes").waitForExistence(timeout: 30))
        measure(metrics: [metric("Stats")], options: manualStop) {
            try? chooseSegment("stats.scope", "All Time")
            XCTAssertTrue(element("stats.booksRead").waitForExistence(timeout: 10))
            stopMeasuring()
            try? chooseSegment("stats.scope", "This Year")
            XCTAssertTrue(element("stats.periodPages").waitForExistence(timeout: 10))
        }
    }

    /// Logging progress from a book's screen: the write, the book's refreshed detail, and the
    /// library's refreshed rows.
    @MainActor
    func testLogProgress() throws {
        try start()
        filter("Reading", "reading")
        XCTAssertTrue(countChanges(from: Self.allBooks))
        open(firstRow(startingWith: "book.Perf Book"))
        try waitFor(element("detail.title"))
        var page = 1
        // From a book's screen the write goes through the book (Book Action); the library list
        // refreshes after it (Library Write is the library's own edits, such as deleting).
        measure(metrics: [metric("Book Action")], options: manualStop) {
            page += 1
            #if os(iOS)
            open(element("action.progress"))
            try? chooseSegment("progress.type", "Percent")
            #endif
            let value = app.textFields["progress.value"]
            XCTAssertTrue(value.waitForExistence(timeout: 10))
            replace(value, with: "\(page)")
            open(element("progress.log"))
            // The new entry, exactly, in the book's history.
            #if os(iOS)
            let entry = "\(page)%"
            #else
            let entry = "Page \(page)"
            #endif
            XCTAssertTrue(
                app.staticTexts.matching(showing(entry)).firstMatch.waitForExistence(timeout: 10))
            stopMeasuring()
        }
    }

    // MARK: - Helpers

    private var libraryMetrics: [XCTMetric] {
        [metric("Library Results"), metric("Library Query")]
    }

    private var manualStop: XCTMeasureOptions {
        let options = XCTMeasureOptions()
        options.invocationOptions = [.manuallyStop]
        options.iterationCount = 10
        return options
    }

    private func metric(_ name: String) -> XCTOSSignpostMetric {
        XCTOSSignpostMetric(subsystem: "com.kafkade.toku", category: "performance", name: name)
    }

    private func firstRow(startingWith prefix: String) -> XCUIElement {
        app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH %@", prefix)
        ).firstMatch
    }

    /// Wait until the library count shows something other than `text`.
    private func countChanges(from text: String) -> Bool {
        let count = app.staticTexts.matching(identifier: "library.count").firstMatch
        return poll(timeout: 15) {
            count.exists && count.label != text && (count.value as? String ?? "") != text
                && (count.label.hasSuffix("books") || (count.value as? String ?? "").hasSuffix("books")
                    || count.label.hasSuffix("book"))
        }
    }

    private func filter(_ name: String, _ status: String, clear: Bool = false) {
        #if os(iOS)
        app.buttons["status.\(status)"].tap()
        #else
        app.descendants(matching: .any)["library.filter"].firstMatch.click()
        app.menuItems[clear ? "Clear Filters" : name].firstMatch.click()
        #endif
    }

    private func sort(by key: String) {
        #if os(iOS)
        app.buttons["library.sort"].tap()
        app.buttons[key].firstMatch.tap()
        #else
        // The Mac table sorts by its column headers.
        // (SwiftUI's header buttons report not hittable; click where they are.)
        app.buttons.matching(NSPredicate(format: "label == %@ OR title == %@", key, key))
            .firstMatch.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5)).click()
        #endif
    }

    private func search(_ text: String) {
        let field = app.searchFields.firstMatch
        #if os(iOS)
        for _ in 0..<3 where !field.exists || !field.isHittable { app.swipeDown() }
        _ = field.waitForExistence(timeout: 10)
        field.tap()
        #else
        _ = field.waitForExistence(timeout: 10)
        field.click()
        field.typeKey("a", modifierFlags: .command)
        #endif
        field.typeText(text)
    }

    private func clearSearch() {
        let field = app.searchFields.firstMatch
        #if os(iOS)
        let current = (field.value as? String) ?? ""
        field.tap()
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        #else
        field.click()
        field.typeKey("a", modifierFlags: .command)
        field.typeKey(.delete, modifierFlags: [])
        #endif
    }

    private func replace(_ field: XCUIElement, with text: String) {
        open(field)
        #if os(macOS)
        field.typeKey("a", modifierFlags: .command)
        #else
        if let current = field.value as? String, !current.isEmpty {
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        #endif
        field.typeText(text)
    }
}
