import XCTest

/// Browse, search, filter, detail, and statistics over the shared demo fixture (R-07, R-10).
/// The app seeds it into a fresh library in its temporary directory (`TOKU_FIXTURE=demo`,
/// Debug builds only). Expected numbers are documented in `crates/toku-db/src/fixtures.rs`.
final class LibraryUITests: XCTestCase {
    private var app: XCUIApplication!
    private var libraryName = ""

    override func setUpWithError() throws {
        continueAfterFailure = false
        libraryName = "toku-uitest-demo-\(UUID().uuidString)"
        app = XCUIApplication()
        app.launchEnvironment["TOKU_DATA_DIR"] = libraryName
        app.launchEnvironment["TOKU_FIXTURE"] = "demo"
    }

    override func tearDownWithError() throws {
        app?.terminate()
    }

    @MainActor
    func testBrowseSearchFilterDetailAndRelaunch() throws {
        app.launch()
        openLibrary()
        try waitFor(element("book.Dune"))
        try waitFor(countLabel("129 books"))

        // Page two: a book that sorts after the first 100 titles.
        #if os(iOS)
        XCTAssertFalse(element("book.The Art of War").exists)
        #endif
        // (A Mac table renders ahead and may load page two by itself.)
        try loadMore()
        try waitFor(element("book.The Art of War"))

        // Search by author, then by title prefix.
        search("gibson")
        try waitFor(element("book.Neuromancer"))
        try waitFor(countLabel("1 book"))
        search("gödel")
        try waitFor(element("book.Gödel's Proof"))
        clearSearch()
        try waitFor(countLabel("129 books"))

        // Status filter.
        filterByStatus("Read")
        try waitFor(countLabel("3 books"))
        XCTAssertTrue(element("book.Imported Classic").waitForExistence(timeout: 10))

        // Detail: identifiers, tags, shelves, history. On the Mac, at a small window width
        // (like CI's 1024-point screen), the detail pane must still be on screen.
        open(element("book.Dune"))
        #if os(macOS)
        // If the window wasn't key (as on CI runners after a menu), AppKit tables use the first
        // click only to activate the window; select with a second click.
        if !element("detail.title").waitForExistence(timeout: 5) { open(element("book.Dune")) }
        #endif
        try waitFor(element("detail.title"))
        XCTAssertTrue(element("detail.title").isHittable, "the detail pane is on screen")
        try waitFor(element("detail.identifiers"))
        for text in ["9780441172719", "Favorites", "dark (mood)"] {
            try waitFor(app.staticTexts.matching(showing(text)).firstMatch)
        }

        // Relaunch on the same library: data persists and nothing is reseeded.
        app.terminate()
        app.launch()
        openLibrary()
        try waitFor(countLabel("129 books"))
        try waitFor(element("book.Dune"))
    }

    @MainActor
    func testGridAndListLayouts() throws {
        app.launch()
        openLibrary()
        try waitFor(element("book.Dune"))
        #if os(iOS)
        app.buttons["library.layout"].tap()
        #else
        app.descendants(matching: .any)["sidebar.grid"].firstMatch.click()
        #endif
        try waitFor(element("book.Dune"))
        try waitFor(element("book.Good Omens"))
    }

    @MainActor
    func testStatisticsThisYearAndAllTime() throws {
        app.launch()
        #if os(iOS)
        app.tabBars.buttons["Stats"].tap()
        #else
        try waitFor(app.descendants(matching: .any)["sidebar.stats"].firstMatch)
        app.descendants(matching: .any)["sidebar.stats"].firstMatch.click()
        #endif
        try waitFor(statValue("stats.periodFinishes", 2))
        try waitFor(statValue("stats.periodPages", 1792))
        let monthly = element("stats.monthly")
        try waitFor(monthly)
        let months = DateFormatter().shortMonthSymbols ?? []
        XCTAssertTrue(
            monthly.label.contains("\(months[0]) 1, \(months[1]) 0, \(months[2]) 1, \(months[3]) 0"),
            monthly.label)

        #if os(iOS)
        let allTime = app.segmentedControls["stats.scope"].buttons["All Time"]
        #else
        let allTime = app.radioGroups["stats.scope"].radioButtons["All Time"]
        #endif
        try waitFor(allTime)
        #if os(iOS)
        allTime.tap()
        #else
        allTime.click()
        #endif
        try waitFor(statValue("stats.booksRead", 3))
        try waitFor(statValue("stats.pagesRead", 1325))
        try waitFor(statValue("stats.periodFinishes", 3))
    }

    // MARK: - Helpers

    private func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    /// Static text is exposed as `label` on iOS and as `value` on macOS.
    private func showing(_ text: String) -> NSPredicate {
        NSPredicate(format: "label == %@ OR value == %@", text, text)
    }

    private func countLabel(_ text: String) -> XCUIElement {
        app.staticTexts.matching(identifier: "library.count").matching(showing(text)).firstMatch
    }

    /// The number shown on a statistics card.
    private func statValue(_ identifier: String, _ value: Int) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
            .staticTexts.matching(showing(value.formatted())).firstMatch
    }

    private func openLibrary() {
        #if os(iOS)
        let tab = app.tabBars.buttons["Library"]
        if tab.waitForExistence(timeout: 30) { tab.tap() }
        #else
        let item = app.descendants(matching: .any)["sidebar.library"].firstMatch
        if item.waitForExistence(timeout: 30) { item.click() }
        #endif
    }

    private func open(_ element: XCUIElement) {
        #if os(iOS)
        element.tap()
        #else
        element.click()
        #endif
    }

    private func loadMore() throws {
        let button = app.buttons["library.loadMore"]
        if element("book.The Art of War").exists { return }
        if button.waitForExistence(timeout: 2) {
            open(button)
        } else {
            // The footer loads the next page by itself once scrolled to.
            #if os(iOS)
            let target = element("book.The Art of War")
            for _ in 0..<60 where !target.exists {
                app.swipeUp(velocity: .fast)
            }
            #endif
        }
    }

    private func search(_ text: String) {
        let field = app.searchFields.firstMatch
        #if os(iOS)
        if !field.exists || !field.isHittable {
            app.tabBars.buttons["Library"].tap()  // Tapping the current tab scrolls to the top.
            for _ in 0..<3 where !field.exists || !field.isHittable { app.swipeDown() }
        }
        _ = field.waitForExistence(timeout: 10)
        field.tap()
        if let current = field.value as? String, !current.isEmpty,
            current != field.placeholderValue
        {
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        field.typeText(text)
        #else
        _ = field.waitForExistence(timeout: 10)
        field.click()
        field.typeKey("a", modifierFlags: .command)
        field.typeText(text)
        #endif
    }

    private func clearSearch() {
        let field = app.searchFields.firstMatch
        #if os(iOS)
        let current = (field.value as? String) ?? ""
        if !current.isEmpty, current != field.placeholderValue {
            field.tap()
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        #else
        field.click()
        field.typeKey("a", modifierFlags: .command)
        field.typeKey(.delete, modifierFlags: [])
        #endif
    }

    private func filterByStatus(_ name: String) {
        #if os(iOS)
        app.buttons["status.read"].tap()
        #else
        let menu = app.descendants(matching: .any)["library.filter"].firstMatch
        menu.click()
        app.menuItems[name].firstMatch.click()
        #endif
    }

    /// Wait for `element`; on timeout, attach the accessibility tree and fail.
    @MainActor
    private func waitFor(
        _ element: XCUIElement, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        if element.waitForExistence(timeout: timeout) { return }
        let tree = XCTAttachment(string: app.debugDescription)
        tree.name = "Accessibility tree"
        tree.lifetime = .keepAlways
        add(tree)
        print(app.debugDescription)
        XCTFail("Timed out waiting for \(element)", file: file, line: line)
        throw NSError(domain: "LibraryUITests", code: 1)
    }
}
