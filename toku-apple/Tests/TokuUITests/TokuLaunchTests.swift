import XCTest

/// Launch smoke test: a fresh library opens and the import screen is reachable.
final class TokuLaunchTests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    @MainActor
    func testLaunchesWithEmptyLibraryAndOpensImport() throws {
        let app = XCUIApplication.toku()
        // A bare name: the app creates a fresh library in its own temporary directory.
        app.launchEnvironment["TOKU_DATA_DIR"] = "toku-uitest-\(UUID().uuidString)"
        app.launch()

        #if os(iOS)
        let more = app.tabBars.buttons["More"]
        try waitFor(more, in: app)
        more.tap()
        // The privacy promise is shown in About (N-10).
        try waitFor(app.descendants(matching: .any)["about.privacy"].firstMatch, in: app)
        let importEntry = app.descendants(matching: .any)["more.import"].firstMatch
        #else
        try waitFor(app.windows.firstMatch, in: app)
        let importEntry = app.descendants(matching: .any)["sidebar.import"].firstMatch
        #endif
        try waitFor(importEntry, in: app)
        #if os(iOS)
        importEntry.tap()
        #else
        importEntry.click()
        #endif

        try waitFor(app.staticTexts["Import from Goodreads"], in: app)
        app.terminate()
    }

    #if os(macOS)
    /// First Mac launch offers the earlier library; starting empty opens the library window.
    @MainActor
    func testFirstMacLaunchOffersTheEarlierLibrary() throws {
        let app = XCUIApplication.toku()
        app.launchEnvironment["TOKU_DATA_DIR"] = "toku-uitest-\(UUID().uuidString)"
        app.launchEnvironment["TOKU_OFFER_LEGACY_MIGRATION"] = "1"
        app.launch()

        let startEmpty = app.buttons["migration.startEmpty"]
        try waitFor(startEmpty, in: app)
        XCTAssertTrue(app.buttons["migration.choose"].exists)
        startEmpty.click()
        try waitFor(app.descendants(matching: .any)["sidebar.import"].firstMatch, in: app)
        app.terminate()
    }
    #endif

    /// Wait for `element`; on timeout, attach the accessibility tree and fail.
    @MainActor
    private func waitFor(
        _ element: XCUIElement, in app: XCUIApplication,
        timeout: TimeInterval = 30, file: StaticString = #filePath, line: UInt = #line
    ) throws {
        if element.waitForExistence(timeout: timeout) { return }
        let tree = XCTAttachment(string: app.debugDescription)
        tree.name = "Accessibility tree"
        tree.lifetime = .keepAlways
        add(tree)
        print(app.debugDescription)
        XCTFail("Timed out waiting for \(element)", file: file, line: line)
        throw ElementNotFound()
    }
}

private struct ElementNotFound: Error {}
