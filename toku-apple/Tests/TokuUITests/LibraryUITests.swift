import XCTest

/// Browse, search, filter, detail, and statistics over the shared demo fixture (R-07, R-10).
/// The app seeds it into a fresh library in its temporary directory (`TOKU_FIXTURE=demo`,
/// Debug builds only). Expected numbers are documented in `crates/toku-db/src/fixtures.rs`.
final class LibraryUITests: TokuUITestCase {
    override func setUpWithError() throws {
        makeApp("demo")
    }

    override func tearDownWithError() throws {
        app?.terminate()
    }

    @MainActor
    func testBrowseSearchFilterDetailAndRelaunch() throws {
        app.launch()
        try openLibrary()
        try waitFor(element("book.Dune"))
        try waitForLibrary(count: "129 books")
        #if os(iOS)
        XCTAssertTrue(element("library.grid").exists, "the layout is pinned to the grid")
        #endif

        // Page two: a book that sorts after the first 100 titles.
        #if os(iOS)
        XCTAssertFalse(element("book.The Art of War").exists)
        #endif
        // (A Mac table renders ahead and may load page two by itself.)
        try loadMore()
        try waitFor(element("book.The Art of War"))

        // Search by author, then by title prefix.
        try search("gibson")
        try waitFor(element("book.Neuromancer"))
        try waitFor(countLabel("1 book"))
        try search("gödel")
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
        try openLibrary()
        try waitForLibrary(count: "129 books")
        try waitFor(element("book.Dune"))
        #if os(iOS)
        XCTAssertTrue(element("library.grid").exists, "still pinned after relaunch")
        #endif
    }

    @MainActor
    func testGridAndListLayouts() throws {
        #if os(iOS)
        // Starts from whichever layout was saved, switches to the other and back.
        makeApp("demo", pinLayout: false)
        app.launch()
        try openLibrary()
        try waitFor(element("book.Dune"))
        let start = element("library.grid").exists ? "library.grid" : "library.list"
        let other = start == "library.grid" ? "library.list" : "library.grid"
        try waitFor(element(start))
        app.buttons["library.layout"].tap()
        try waitFor(element(other))
        try waitFor(element("book.Dune"))
        try waitFor(element("book.Good Omens"))
        app.buttons["library.layout"].tap()
        try waitFor(element(start))
        try waitFor(element("book.Dune"))
        #else
        app.launch()
        try openLibrary()
        try waitFor(element("book.Dune"))
        app.descendants(matching: .any)["sidebar.grid"].firstMatch.click()
        try waitFor(element("book.Dune"))
        try waitFor(element("book.Good Omens"))
        #endif
    }

    #if os(macOS)
    /// #337: the book inspector shows only beside the screens that list books. Statistics,
    /// Import, and Backup & Export get its width; back in the library it returns with the book
    /// that was selected.
    @MainActor
    func testBookInspectorShowsOnlyBesideBookScreens() throws {
        app.launch()
        try openLibrary()
        try waitFor(element("book.Dune"))
        open(element("book.Dune"))
        if !element("detail.title").waitForExistence(timeout: 5) { open(element("book.Dune")) }
        let dune = app.descendants(matching: .any).matching(identifier: "detail.title")
            .matching(showing("Dune")).firstMatch
        try waitFor(dune)
        let window = app.windows.firstMatch.frame
        let pane = element("bookPane")
        let besideBooks = pane.frame
        XCTAssertGreaterThanOrEqual(besideBooks.width, 280, "the inspector shows the book")
        XCTAssertEqual(besideBooks.maxX, window.maxX, accuracy: 1)
        // On CI's 1024-point screen the content once ran past both edges of the window.
        XCTAssertGreaterThanOrEqual(
            app.descendants(matching: .any)["sidebar.library"].firstMatch.frame.minX, window.minX,
            "the sidebar starts inside the window")
        for (entry, shown) in [
            ("sidebar.stats", "stats.periodFinishes"), ("sidebar.import", "import.choose"),
            ("sidebar.backup", "backup.create"),
        ] {
            app.descendants(matching: .any)[entry].firstMatch.click()
            try waitFor(element(shown))
            try waitForGone(pane)
            XCTAssertFalse(element("detail.edit").exists, "no book toolbar beside \(entry)")
            XCTAssertFalse(
                app.windows.firstMatch.staticTexts.matching(showing("Dune")).firstMatch.exists,
                "no book title beside \(entry)")
            if entry == "sidebar.stats" {
                // The chart spans the screen, now into where the inspector was.
                XCTAssertGreaterThan(element("stats.monthly").frame.maxX, besideBooks.minX + 100)
            }
        }
        app.descendants(matching: .any)["sidebar.library"].firstMatch.click()
        try waitFor(dune)
        XCTAssertEqual(pane.frame, besideBooks, "the inspector is back as it was")
    }

    /// #324: the library table never scrolls sideways. Its columns once added up to more than
    /// the library's width on a 1024-point screen, and the horizontal scroll bar covered the
    /// last row; now the table drops columns that don't fit. Checked at the window's first
    /// size and at its narrowest, with scroll bars always shown (as on hosted runners).
    @MainActor
    func testLibraryTableFitsItsColumn() throws {
        app.launchArguments += ["-AppleShowScrollBars", "Always"]
        app.launch()
        try openLibrary()
        try waitFor(element("book.Dune"))
        let window = app.windows.firstMatch
        let table = window.outlines.matching(NSPredicate(format: "label == %@", "Library")).firstMatch
        try waitFor(table)

        func assertFits(_ size: String) {
            let frame = table.frame
            let columns = table.tableColumns.allElementsBoundByIndex.map(\.frame)
            XCTAssertGreaterThanOrEqual(columns.count, 3, "Title, Author, and Status at \(size)")
            for column in columns {
                XCTAssertLessThanOrEqual(column.maxX, frame.maxX + 1, "a column ends inside the table at \(size)")
            }
            let sideways = window.scrollBars.allElementsBoundByIndex.map(\.frame)
                .filter { $0.width > $0.height && $0.intersects(frame) }
            XCTAssertEqual(sideways, [], "no horizontal scroll bar under the library at \(size)")
        }

        assertFits("\(Int(window.frame.width)) points")
        // Drag the window's corner past its minimum width (984).
        let corner = window.coordinate(withNormalizedOffset: CGVector(dx: 1, dy: 1))
            .withOffset(CGVector(dx: -2, dy: -2))
        corner.press(forDuration: 0.2, thenDragTo: corner.withOffset(CGVector(dx: -600, dy: 0)))
        _ = poll(timeout: 5) { window.frame.width <= 1000 }
        XCTAssertLessThanOrEqual(window.frame.width, 1000, "the window narrowed to about its minimum")
        try waitFor(element("book.Dune"))
        assertFits("\(Int(window.frame.width)) points")
    }
    #endif

    #if os(iOS)
    /// #341: at the largest text size, grid cards don't overlap (a tap between two opened the
    /// neighbour), and a tap on a card's far edge opens that card's book.
    @MainActor
    func testGridCardsKeepToTheirColumnsAtAccessibilityTextSize() throws {
        app.launchArguments += [
            "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
        ]
        app.launch()
        try openLibrary()
        try waitFor(element("library.grid"))
        try waitFor(element("book.Dune"))
        let matches = app.descendants(matching: .any)
            .matching(NSPredicate(format: "identifier BEGINSWITH 'book.'"))
            .allElementsBoundByIndex.filter(\.exists).map(\.frame)
        // A card's parts can carry its identifier too; compare whole cards.
        let cards = matches.filter { frame in !matches.contains { $0 != frame && $0.contains(frame) } }
        XCTAssertGreaterThanOrEqual(cards.count, 2, "enough cards to compare")
        for (index, card) in cards.enumerated() {
            XCTAssertGreaterThanOrEqual(card.minX, app.frame.minX, "card \(index) starts on screen")
            XCTAssertLessThanOrEqual(card.maxX, app.frame.maxX, "card \(index) ends on screen")
            for other in cards[(index + 1)...] {
                XCTAssertFalse(card.intersects(other), "cards overlap: \(card) and \(other)")
            }
        }
        // Beside the cover, near the trailing edge (where a neighbour's card used to reach over),
        // on a card whose point is on screen once scrolled.
        app.swipeUp()
        Thread.sleep(forTimeInterval: 1)
        let tabBarTop = app.tabBars.firstMatch.frame.minY
        let offset = CGVector(dx: 0.95, dy: 0.3)
        let target = try XCTUnwrap(
            app.descendants(matching: .any)
                .matching(NSPredicate(format: "identifier BEGINSWITH 'book.'"))
                .allElementsBoundByIndex.first { card in
                    let frame = card.frame
                    let y = frame.minY + frame.height * offset.dy
                    return frame.width > app.frame.width / 2 && y > 150 && y < tabBarTop - 20
                }, "a card with its far edge on screen")
        let title = String(target.identifier.dropFirst("book.".count))
        target.coordinate(withNormalizedOffset: offset).tap()
        try waitFor(
            app.descendants(matching: .any).matching(identifier: "detail.title")
                .matching(showing(title)).firstMatch)
    }
    #endif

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

        try chooseSegment("stats.scope", "All Time")
        try waitFor(statValue("stats.booksRead", 3))
        try waitFor(statValue("stats.pagesRead", 1325))
        try waitFor(statValue("stats.periodFinishes", 3))
    }

    #if os(iOS)
    /// Wait until `element` has stayed in place for two seconds. A key typed by a test hides the
    /// on-screen keyboard for a moment, and a half-height sheet moves with it: down, still for
    /// over half a second, then up again. CI tapped Log Progress in that pause, and the button
    /// had moved 345 points by the time the tap landed.
    @MainActor
    private func waitForStill(
        _ element: XCUIElement, file: StaticString = #filePath, line: UInt = #line
    ) throws {
        var last = CGRect.null
        var since = Date()
        try waitFor(element, toBe: "still", file: file, line: line) {
            let frame = $0.frame
            if frame != last {
                last = frame
                since = Date()
            }
            return Date().timeIntervalSince(since) >= 2
        }
    }
    #endif

    /// R-08: start a want-to-read book, log progress, finish with a half-star rating and a
    /// note, see the history, delete the progress entry, and see the finish in statistics.
    @MainActor
    func testStartLogFinishAndDeleteProgress() throws {
        app.launch()
        try openLibrary()
        try waitFor(element("book.Dune"))
        try search("neuromancer")
        try waitFor(countLabel("1 book"))
        open(element("book.Neuromancer"))
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(element("book.Neuromancer")) }
        #endif
        try waitFor(element("action.start"))
        XCTAssertFalse(element("action.finish").exists, "Want to Read can't be finished")
        open(element("action.start"))

        // Progress: a quick sheet on iPhone, inline on the Mac.
        #if os(iOS)
        try waitFor(element("action.progress"))
        open(element("action.progress"))
        try chooseSegment("progress.type", "Percent")
        #else
        try waitFor(element("progress.log"))
        #endif
        let value = app.textFields["progress.value"]
        try waitFor(value)
        open(value)
        #if os(macOS)
        value.typeKey("a", modifierFlags: .command)
        #else
        if let current = value.value as? String, !current.isEmpty {
            value.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count))
        }
        #endif
        try typeExactly("40", into: value)
        #if os(iOS)
        try waitForStill(element("progress.log"))
        #endif
        open(element("progress.log"))
        #if os(iOS)
        try waitFor(app.staticTexts.matching(showing("40%")).firstMatch)
        #else
        try waitFor(app.staticTexts.matching(showing("Page 40")).firstMatch)
        #endif

        // Finish with 4.5 stars and a note.
        try waitFor(element("action.finish"))
        open(element("action.finish"))
        try waitFor(element("rating.star.5"))
        open(element("rating.star.5"))
        open(element("rating.star.5"))  // Second tap: half star.
        let note = app.textViews["finish.note"]
        open(note)
        try typeExactly("Great ride.", into: note)
        open(element("finish.save"))

        try waitFor(element("action.start"))  // "Read Again"
        // The finished reading carries the note (one combined row).
        try waitFor(
            app.descendants(matching: .any).matching(identifier: "history.session").matching(
                NSPredicate(
                    format: "label CONTAINS %@ OR value CONTAINS %@", "Great ride.", "Great ride.")
            ).firstMatch)

        // Delete the mistaken progress entry.
        let row = element("detail.history").descendants(matching: .any)["history.progress"]
        try waitFor(row)
        open(element("history.progress.delete"))
        #if os(macOS)
        // Search the window (the dialog is its sheet): a Mac with a Touch Bar, like CI
        // runners, mirrors dialog buttons there, and those can't be clicked.
        let confirm = app.windows.firstMatch.buttons["Delete"].firstMatch
        #else
        let confirm = app.buttons["Delete"].firstMatch
        #endif
        try waitFor(confirm)
        open(confirm)
        // The dialog closed (so the tap reached it), then the row goes away. Look only inside
        // the history section: whole-app queries take seconds each on a busy CI simulator.
        try waitForGone(confirm)
        try waitForGone(row)

        // The finish counts this year.
        #if os(iOS)
        app.tabBars.buttons["Stats"].tap()
        #else
        app.descendants(matching: .any)["sidebar.stats"].firstMatch.click()
        #endif
        try waitFor(statValue("stats.periodFinishes", 3))
        try waitFor(statValue("stats.periodPages", 2063))
    }

    // MARK: - Helpers

    /// The number shown on a statistics card.
    private func statValue(_ identifier: String, _ value: Int) -> XCUIElement {
        app.descendants(matching: .any).matching(identifier: identifier).firstMatch
            .staticTexts.matching(showing(value.formatted())).firstMatch
    }

    private func loadMore() throws {
        let button = app.buttons["library.loadMore"]
        if element("book.The Art of War").exists { return }
        if button.waitForExistence(timeout: 2) {
            open(button)
        } else {
            // The footer loads the next page by itself once scrolled to.
            #if os(macOS)
            // Rows load as the table scrolls.
            let target = element("book.The Art of War")
            for list in [app.tables.firstMatch, app.outlines.firstMatch] where list.exists {
                for _ in 0..<10 where !target.exists { list.scroll(byDeltaX: 0, deltaY: -800) }
            }
            #endif
            #if os(iOS)
            // Query the accessibility tree every few swipes, not after each one: frequent
            // queries of a 100-book grid can time out on a busy simulator.
            let target = element("book.The Art of War")
            for _ in 0..<12 where !target.exists {
                for _ in 0..<5 { app.swipeUp(velocity: .fast) }
            }
            #endif
        }
    }

    @MainActor
    private func search(_ text: String) throws {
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
        try typeExactly(text, into: field)
        #else
        _ = field.waitForExistence(timeout: 10)
        field.click()
        field.typeKey("a", modifierFlags: .command)
        try typeExactly(text, into: field)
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
}
