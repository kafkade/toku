import XCTest

/// Shared helpers for the app's UI tests (iPhone and Mac).
class TokuUITestCase: XCTestCase {
    var app: XCUIApplication!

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

    func openLibrary() {
        #if os(iOS)
        let tab = app.tabBars.buttons["Library"]
        if tab.waitForExistence(timeout: 30) { tab.tap() }
        #else
        let item = app.descendants(matching: .any)["sidebar.library"].firstMatch
        if item.waitForExistence(timeout: 30) { item.click() }
        #endif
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

    private func attachTree() {
        let tree = XCTAttachment(string: app.debugDescription)
        tree.name = "Accessibility tree"
        tree.lifetime = .keepAlways
        add(tree)
        print(app.debugDescription)
    }
}
