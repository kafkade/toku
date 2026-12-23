import XCTest

/// Shared helpers for the app's UI tests (iPhone and Mac).
class TokuUITestCase: XCTestCase {
    var app: XCUIApplication!

    /// A fresh app on a throwaway library (`TOKU_DATA_DIR`, a new `toku-uitest-<prefix>-…` folder),
    /// seeded with `fixture` (Debug builds). `stub` answers Open Library calls in-process, so no
    /// test touches the network (`offline` still runs the cover pipeline, which backs off).
    /// The iPhone library layout is pinned to the grid through the launch arguments (they
    /// override the persisted `library.layout` without changing it), so earlier tests and runs
    /// can't decide which layout a test sees; tests that switch layouts pass `pinLayout: false`.
    func makeApp(
        _ prefix: String, fixture: String? = "demo", stub: String = "offline",
        pinLayout: Bool = true, environment: [String: String] = [:]
    ) {
        continueAfterFailure = false
        app = .toku()
        app.launchEnvironment["TOKU_DATA_DIR"] = "toku-uitest-\(prefix)-\(UUID().uuidString)"
        if let fixture { app.launchEnvironment["TOKU_FIXTURE"] = fixture }
        app.launchEnvironment["TOKU_METADATA_STUB"] = stub
        for (key, value) in environment { app.launchEnvironment[key] = value }
        if pinLayout { app.launchArguments += ["-library.layout", "grid"] }
    }

    func element(_ identifier: String) -> XCUIElement {
        app.descendants(matching: .any)[identifier].firstMatch
    }

    /// Static text is exposed as `label` on iOS and as `value` on macOS.
    func showing(_ text: String) -> NSPredicate {
        NSPredicate(format: "label == %@ OR value == %@", text, text)
    }

    func countLabel(_ text: String) -> XCUIElement {
        app.staticTexts.matching(identifier: "library.count").matching(showing(text)).firstMatch
    }

    /// Show the library's root: the Library tab (iPhone) or sidebar item (Mac), deciding from
    /// what is on screen before each tap. Fails with the accessibility tree (and the launch
    /// error's text) when the navigation or the library never appears.
    @MainActor
    func openLibrary(file: StaticString = #filePath, line: UInt = #line) throws {
        #if os(iOS)
        let item = app.tabBars.buttons["Library"]
        #else
        let item = app.descendants(matching: .any)["sidebar.library"].firstMatch
        #endif
        let root = inWindow("library.add")
        let launchFailed = element("launch.retry")
        _ = poll(timeout: 30) { item.exists || launchFailed.exists }
        guard item.exists, !launchFailed.exists else {
            attachTree()
            XCTFail("No library navigation\(launchErrorText())", file: file, line: line)
            throw NSError(domain: "TokuUITests", code: 3)
        }
        #if os(iOS)
        if item.isSelected {
            // Already on the Library tab: done at its root; with a book pushed, tapping the
            // selected tab pops it.
            if root.exists { return }
            open(item)
        } else {
            open(item)
            try waitFor(item, toBe: "selected", file: file, line: line) { $0.isSelected }
            if !root.waitForExistence(timeout: 5) {
                // The Library stack kept a pushed book: tapping the selected tab pops it.
                try waitFor(element("detail.title"), file: file, line: line)
                open(item)
            }
        }
        #else
        open(item)
        #endif
        try waitFor(root, file: file, line: line)
    }

    /// The launch error screen's text, if it is showing.
    func launchErrorText() -> String {
        guard element("launch.retry").exists else { return "" }
        let texts = app.staticTexts.allElementsBoundByIndex.map {
            $0.label.isEmpty ? ($0.value as? String ?? "") : $0.label
        }
        return " (launch error: \(texts.joined(separator: " — ")))"
    }

    /// Wait until `condition` holds for `element`; on timeout, attach the tree and fail.
    @MainActor
    func waitFor(
        _ element: XCUIElement, toBe description: String, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line,
        _ condition: @escaping (XCUIElement) -> Bool
    ) throws {
        if poll(timeout: timeout, { element.exists && condition(element) }) { return }
        attachTree()
        XCTFail("Not \(description) after \(Int(timeout)) s: \(element)", file: file, line: line)
        throw NSError(domain: "TokuUITests", code: 7)
    }

    /// Wait until the library shows `count` (for example "129 books"). On timeout, fail with
    /// what it shows instead: the launch error, a loading or failed query, an empty library, no
    /// matches, or rows with another count.
    @MainActor
    func waitForLibrary(
        count: String, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        if countLabel(count).waitForExistence(timeout: timeout) { return }
        let shown = app.staticTexts.matching(identifier: "library.count").firstMatch
        let state: String
        if element("launch.retry").exists {
            state = "the launch error screen\(launchErrorText())"
        } else if element("library.error").exists {
            state = "a failed query (library.error)"
        } else if element("library.loading").exists {
            state = "the first query still loading"
        } else if element("library.empty").exists {
            state = "an empty library"
        } else if element("library.noResults").exists {
            state = "no matches for the search or filters"
        } else if shown.exists {
            // Static text is a value on the Mac and a label on iOS.
            let text = (shown.value as? String).flatMap { $0.isEmpty ? nil : $0 } ?? shown.label
            state = "the count \"\(text)\""
        } else if app.descendants(matching: .any).matching(
            NSPredicate(format: "identifier BEGINSWITH 'book.'")
        ).firstMatch.exists {
            state = "books without a count"
        } else {
            state = "no library content"
        }
        attachTree()
        XCTFail("Expected \"\(count)\", but the library shows \(state)", file: file, line: line)
        throw NSError(domain: "TokuUITests", code: 4)
    }

    /// Choose `title` in the segmented picker `identifier` with one tap, then wait for it to be
    /// selected and, if given, for `pane` (an element of the screen it switches to) to be
    /// hittable. On the Mac, only the window (and its sheets) is searched: a Mac with a Touch
    /// Bar mirrors some controls there, and those can't be clicked. A tap that selects another
    /// segment fails with the tree and a screenshot (#304), never a second tap.
    @MainActor
    func chooseSegment(
        _ identifier: String, _ title: String, pane: String? = nil,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let segment = self.segment(identifier, title)
        try waitForHittable(segment, file: file, line: line)
        open(segment)
        try waitForSegment(identifier, title, pane: pane, file: file, line: line)
    }

    /// Wait until `title` is the selected segment of `identifier` and `pane` is hittable.
    @MainActor
    func waitForSegment(
        _ identifier: String, _ title: String, pane: String? = nil, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let segment = self.segment(identifier, title)
        let paneElement = pane.map { inWindow($0) }
        let settled = poll(timeout: timeout) {
            self.isSelected(segment) && (paneElement.map { $0.exists && $0.isHittable } ?? true)
        }
        if settled { return }
        let selected = segments(identifier).allElementsBoundByIndex
            .filter { isSelected($0) }.map(\.label)
        let frames = segments(identifier).allElementsBoundByIndex
            .map { "\($0.label) \($0.frame)" }.joined(separator: ", ")
        attachTree()
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.lifetime = .keepAlways
        add(shot)
        XCTFail(
            "Expected \"\(title)\" selected in \(identifier)"
                + (pane.map { " showing \($0)" } ?? "")
                + "; selected: \(selected), segments: \(frames)",
            file: file, line: line)
        throw NSError(domain: "TokuUITests", code: 5)
    }

    // MARK: - Adding a book (shared by the add and import tests)

    @MainActor
    func startAdding() throws {
        #if os(iOS)
        let add = app.buttons["library.add"]
        try waitFor(add)
        add.tap()
        // No camera in the Simulator: the scanner offers typing the ISBN.
        let type = inWindow("scan.typeISBN")
        try waitFor(type)
        type.tap()
        #else
        // ⌘N; if the window wasn't key yet (as on CI runners), activate it and press again.
        app.typeKey("n", modifierFlags: .command)
        if !inWindow("add.mode").waitForExistence(timeout: 5) {
            app.windows.firstMatch.click()
            app.typeKey("n", modifierFlags: .command)
        }
        #endif
        // Wait for the ISBN screen itself, not just the picker (which the scan screen shows
        // too), so the next mode change never overlaps this one (#304).
        try waitForSegment("add.mode", "ISBN", pane: "add.isbn")
    }

    @MainActor
    func typeISBN(_ isbn: String) throws {
        try chooseSegment("add.mode", "ISBN", pane: "add.isbn")
        try type(isbn, into: "add.isbn")
        open(inWindow("add.lookup"))
    }

    @MainActor
    func type(_ text: String, into identifier: String) throws {
        let field = inWindow(identifier)
        try waitFor(field)
        open(field)
        try typeExactly(text, into: field)
    }

    /// Type `text` into the focused `field` a key at a time, each confirmed on screen before the
    /// next, so the field ends up holding exactly `text` (any text it held is cleared first). A
    /// trailing Return (`\n`) is pressed once the text is confirmed; what it does (submit, add a
    /// tag, clear the field) is the caller's to check.
    ///
    /// Typed all at once on a busy machine, text goes wrong in two ways:
    /// - the simulator drops keystrokes anywhere in it: `9780002235730` arrived as
    ///   `978000223573` on the self-hosted runner and as `97800022730` under CPU load;
    /// - SwiftUI's text binding misses the last edit: the field showed "cabal" for over a second
    ///   while the app searched "caba", and ending editing reset the field to "caba" (screen
    ///   recording of a stressed run). The app only knows the binding, so the test acted on
    ///   text the app didn't have. Under CPU load that happened in 2 of 11 runs typed at once,
    ///   and in none of 19 typed a key at a time.
    @MainActor
    func typeExactly(
        _ text: String, into field: XCUIElement,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let returns = text.reversed().prefix(while: { $0 == "\n" }).count
        let body = String(text.dropLast(returns))
        try typeConfirmed(body, into: field, file: file, line: line)
        if returns > 0 {
            field.typeText(String(repeating: "\n", count: returns))
        }
    }

    @MainActor
    private func typeConfirmed(
        _ text: String, into field: XCUIElement, file: StaticString, line: UInt
    ) throws {
        if text.isEmpty { return }
        if !typedText(in: field).isEmpty { try clear(field, file: file, line: line) }
        var typed = ""
        for character in text {
            let next = typed + String(character)
            var landed = false
            for _ in 0..<3 where !landed {
                field.typeText(String(character))
                landed = poll(timeout: 2) { holds(field, next) }
                if !landed && !holds(field, typed) { break }
            }
            guard landed else {
                attachTree()
                XCTFail(
                    "Typing \(text.debugDescription) left \(typedText(in: field).debugDescription)",
                    file: file, line: line)
                throw NSError(domain: "TokuUITests", code: 8)
            }
            typed = next
        }
    }

    /// The text in `field`: an empty field reports its placeholder as its value.
    func typedText(in field: XCUIElement) -> String {
        let value = field.value as? String ?? ""
        return value == field.placeholderValue ? "" : value
    }

    /// Whether `field` holds `text`. A secure field shows bullets, so only its length counts.
    private func holds(_ field: XCUIElement, _ text: String) -> Bool {
        let shown = typedText(in: field)
        return field.elementType == .secureTextField ? shown.count == text.count : shown == text
    }

    /// Empty the focused `field`, repeating the deletes that a busy simulator drops.
    @MainActor
    private func clear(_ field: XCUIElement, file: StaticString, line: UInt) throws {
        for _ in 0..<3 where !typedText(in: field).isEmpty {
            #if os(iOS)
            let count = typedText(in: field).count
            field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: count + 2))
            #else
            field.typeKey("a", modifierFlags: .command)
            field.typeKey(.delete, modifierFlags: [])
            #endif
            _ = poll(timeout: 2) { typedText(in: field).isEmpty }
        }
        if !typedText(in: field).isEmpty {
            attachTree()
            XCTFail("Couldn't clear \(field)", file: file, line: line)
            throw NSError(domain: "TokuUITests", code: 9)
        }
    }

    @MainActor
    func waitForAddScreenToClose() throws {
        try waitForGone(inWindow("add.mode"))
    }

    /// An element of the front window (and its sheets) on the Mac; anywhere on iOS.
    func inWindow(_ identifier: String) -> XCUIElement {
        allInWindow(identifier).firstMatch
    }

    /// Elements with `identifier` in the front window (and its sheets) on the Mac; anywhere
    /// on iOS.
    func allInWindow(_ identifier: String) -> XCUIElementQuery {
        #if os(macOS)
        app.windows.firstMatch.descendants(matching: .any).matching(identifier: identifier)
        #else
        app.descendants(matching: .any).matching(identifier: identifier)
        #endif
    }

    private func segments(_ identifier: String) -> XCUIElementQuery {
        #if os(iOS)
        app.segmentedControls[identifier].buttons
        #else
        app.windows.firstMatch.radioGroups[identifier].radioButtons
        #endif
    }

    private func segment(_ identifier: String, _ title: String) -> XCUIElement {
        segments(identifier)[title]
    }

    /// Mac radio buttons report their state as the value 1.
    private func isSelected(_ element: XCUIElement) -> Bool {
        guard element.exists else { return false }
        #if os(macOS)
        return (element.value as? Int) == 1 || element.isSelected
        #else
        return element.isSelected
        #endif
    }

    /// Re-check `condition` until it holds or `timeout` passes.
    func poll(timeout: TimeInterval, _ condition: () -> Bool) -> Bool {
        let deadline = Date().addingTimeInterval(timeout)
        while !condition() {
            if Date() > deadline { return false }
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        }
        return true
    }

    @MainActor
    func waitForHittable(
        _ element: XCUIElement, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        try waitFor(element, toBe: "hittable", timeout: timeout, file: file, line: line) {
            $0.isHittable
        }
    }

    func open(_ element: XCUIElement) {
        #if os(iOS)
        element.tap()
        #else
        element.click()
        #endif
    }

    /// Wait for `element` to disappear; on timeout, attach the accessibility tree and fail.
    @MainActor
    func waitForGone(
        _ element: XCUIElement, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        let gone = XCTNSPredicateExpectation(
            predicate: NSPredicate(format: "exists == false"), object: element)
        if XCTWaiter().wait(for: [gone], timeout: timeout) == .completed { return }
        attachTree()
        XCTFail("Still showing after \(Int(timeout)) s: \(element)", file: file, line: line)
        throw NSError(domain: "TokuUITests", code: 2)
    }

    /// Wait for `element`; on timeout, attach the accessibility tree and fail.
    @MainActor
    func waitFor(
        _ element: XCUIElement, timeout: TimeInterval = 30,
        file: StaticString = #filePath, line: UInt = #line
    ) throws {
        if element.waitForExistence(timeout: timeout) { return }
        attachTree()
        XCTFail("Timed out waiting for \(element)", file: file, line: line)
        throw NSError(domain: "TokuUITests", code: 1)
    }

    func attachTree() {
        let tree = XCTAttachment(string: app.debugDescription)
        tree.name = "Accessibility tree"
        tree.lifetime = .keepAlways
        add(tree)
        // What was on screen: the tree has no pixels (a contrast failure needs them).
        let screen = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
        screen.name = "Screen"
        screen.lifetime = .keepAlways
        add(screen)
        print(app.debugDescription)
    }
}

extension XCUIApplication {
    /// The app under test. On the Mac it ignores saved window state: after a crash, macOS
    /// otherwise asks whether to reopen the windows, and that alert blocks every later launch.
    static func toku() -> XCUIApplication {
        let app = XCUIApplication()
        #if os(macOS)
        app.launchArguments += ["-ApplePersistenceIgnoreState", "YES"]
        #endif
        return app
    }
}
