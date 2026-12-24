import XCTest

/// Editing and deleting a book (R-09) on iPhone and Mac, over the demo fixture: the edit sheet
/// saves metadata, authors, tags, and shelves; Cancel asks before losing changes; Delete (from
/// the sheet, the book's ⋯ menu, or a library menu) always asks first.
final class EditBookUITests: TokuUITestCase {
    override func setUpWithError() throws {
        makeApp("edit")
    }

    override func tearDownWithError() throws {
        app?.terminate()
    }

    @MainActor
    func testEditMetadataAuthorsTagsAndShelves() throws {
        try openBook("Dune")
        try startEditing()
        attachScreenshot("Edit sheet")

        try replaceText(in: "edit.title", with: "Dune (Deluxe)")
        try reveal("edit.addAuthor")
        open(inWindow("edit.addAuthor"))
        try type("Brian Herbert", into: "edit.author.1")
        // The row menu moves a contributor within its group.
        open(inWindow("edit.authorMenu.1"))
        let moveUp = app.buttons["Move Up"].firstMatch.exists
            ? app.buttons["Move Up"].firstMatch : app.menuItems["Move Up"].firstMatch
        try waitFor(moveUp)
        open(moveUp)

        try reveal("edit.tagField")
        try type("desert\n", into: "edit.tagField")
        try waitFor(inWindow("edit.tag.desert"))
        try reveal("edit.newShelf")
        try type("To Re-read\n", into: "edit.newShelf")
        try waitFor(inWindow("edit.shelf.To Re-read"))
        try reveal("edit.shelf.Favorites")
        open(inWindow("edit.shelf.Favorites"))
        attachScreenshot("Edited")

        open(inWindow("edit.save"))
        try waitForGone(inWindow("edit.title"))
        try waitFor(app.staticTexts.matching(showing("Dune (Deluxe)")).firstMatch)
        for text in ["Brian Herbert, Frank Herbert", "desert", "To Re-read"] {
            try waitFor(app.staticTexts.matching(showing(text)).firstMatch)
        }
        XCTAssertFalse(
            app.staticTexts.matching(showing("Favorites")).firstMatch.exists,
            "Dune was taken off Favorites")
    }

    @MainActor
    func testCancelWithChangesAsksBeforeDiscarding() throws {
        try openBook("Dune")
        try startEditing()
        try replaceText(in: "edit.title", with: "Not Saved")
        open(inWindow("edit.cancel"))
        try waitFor(dialogButtons["Discard Changes"].firstMatch)
        cancelConfirmation(keeping: "Keep Editing")
        try waitForGone(dialogButtons["Discard Changes"].firstMatch)
        try waitFor(inWindow("edit.title"))
        open(inWindow("edit.cancel"))
        let discard = dialogButtons["Discard Changes"].firstMatch
        try waitFor(discard)
        open(discard)
        try waitForGone(inWindow("edit.title"))
        try waitFor(app.staticTexts.matching(identifier: "detail.title").matching(showing("Dune")).firstMatch)
    }

    @MainActor
    func testDeleteFromTheSheetAndFromTheMenuAsksFirst() throws {
        // From the edit sheet.
        try openBook("Dune")
        try startEditing()
        #if os(iOS)
        try reveal("edit.delete")  // The Mac has it in the sheet's button bar.
        #endif
        open(inWindow("edit.delete"))
        try confirmDeletion()
        try waitForGone(inWindow("edit.title"))
        try waitForBookToLeave("Dune")

        // From the book's ⋯ menu: cancel first, then delete.
        try openBook("Gödel's Proof")
        try chooseDeleteFromMenu()
        try waitFor(deleteConfirmation)
        cancelConfirmation(keeping: "Cancel")
        try waitForGone(deleteConfirmation)
        try waitFor(element("detail.title"))
        try chooseDeleteFromMenu()
        try confirmDeletion()
        try waitForBookToLeave("Gödel's Proof")
    }

    @MainActor
    func testALibraryMenuDeleteAsksFirst() throws {
        app.launch()
        try openLibrary()
        let book = element("book.Good Omens")
        try waitFor(book)
        #if os(iOS)
        book.press(forDuration: 1.0)
        #else
        book.rightClick()
        #endif
        let item = app.buttons["Delete Book\u{2026}"].firstMatch.exists
            ? app.buttons["Delete Book\u{2026}"].firstMatch
            : app.menuItems["Delete Book\u{2026}"].firstMatch
        try waitFor(item)
        open(item)
        try confirmDeletion()
        try waitForGone(element("book.Good Omens"))
    }

    // MARK: - Steps

    @MainActor
    private func openBook(_ title: String) throws {
        if app.state != .runningForeground { app.launch() }
        try openLibrary()
        let book = element("book.\(title)")
        try waitFor(book)
        open(book)
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(book) }
        #endif
        try waitFor(app.staticTexts.matching(identifier: "detail.title").matching(showing(title)).firstMatch)
    }

    @MainActor
    private func startEditing() throws {
        let edit = element("detail.edit")
        try waitForHittable(edit)
        open(edit)
        try waitFor(inWindow("edit.title"))
    }

    @MainActor
    private func chooseDeleteFromMenu() throws {
        let more = element("detail.more")
        try waitForHittable(more)
        open(more)
        let item = app.buttons["detail.delete"].firstMatch.exists
            ? app.buttons["detail.delete"].firstMatch
            : app.menuItems["Delete Book\u{2026}"].firstMatch
        try waitFor(item)
        open(item)
    }

    /// The confirmation's destructive button (not the sheet's own Delete Book row).
    /// Buttons of the app's windows, with their sheets and alerts. On a Mac with a Touch Bar
    /// (hosted CI runners have one) a dialog's buttons are mirrored there too, and a title query
    /// can match the Touch Bar copy, which can't be clicked.
    private var dialogButtons: XCUIElementQuery {
        #if os(macOS)
        app.windows.buttons
        #else
        app.buttons
        #endif
    }

    private var deleteConfirmation: XCUIElement {
        dialogButtons
            .matching(NSPredicate(format: "label == 'Delete Book' AND identifier != 'edit.delete'"))
            .firstMatch
    }

    @MainActor
    private func confirmDeletion() throws {
        try waitFor(deleteConfirmation)
        open(deleteConfirmation)
    }

    /// Dismiss a confirmation without choosing: its cancel button where it has one (the Mac),
    /// else a tap outside its popover (iPhone shows only the destructive choice).
    @MainActor
    private func cancelConfirmation(keeping title: String) {
        #if os(iOS)
        // iOS 26 shows the dialog as a popover holding only the destructive button; its system
        // dismiss region is the way out.
        let outside = app.otherElements["PopoverDismissRegion"].firstMatch
        if outside.waitForExistence(timeout: 3) {
            outside.tap()
        } else {
            dialogButtons[title].firstMatch.tap()
        }
        #else
        let button = dialogButtons[title].firstMatch
        if button.waitForExistence(timeout: 3) {
            open(button)
        } else {
            app.typeKey(.escape, modifierFlags: [])
        }
        #endif
    }

    /// The deleted book's screen closes (iPhone pops; Mac clears the detail) and the library no
    /// longer lists it.
    @MainActor
    private func waitForBookToLeave(_ title: String) throws {
        try waitForGone(app.staticTexts.matching(identifier: "detail.title").matching(showing(title)).firstMatch)
        try openLibrary()
        try waitForGone(element("book.\(title)"))
    }

    @MainActor
    private func replaceText(in identifier: String, with text: String) throws {
        let field = inWindow(identifier)
        try waitFor(field)
        open(field)
        #if os(iOS)
        let current = (field.value as? String) ?? ""
        field.typeText(String(repeating: XCUIKeyboardKey.delete.rawValue, count: current.count + 2))
        #else
        field.typeKey("a", modifierFlags: .command)
        field.typeKey(.delete, modifierFlags: [])
        #endif
        try typeExactly(text, into: field)
    }

    /// Scroll the edit form until `identifier` is on screen (form rows load as they appear) and,
    /// on the Mac, clear of the sheet's button bar, which floats over the form's end.
    @MainActor
    private func reveal(_ identifier: String) throws {
        let target = inWindow(identifier)
        #if os(iOS)
        for _ in 0..<8 where !(target.exists && target.isHittable) {
            app.swipeUp(velocity: .slow)
        }
        #else
        // The test shares the desktop: bring the app forward before clicking into the sheet.
        app.activate()
        let sheet = app.windows.firstMatch.sheets.firstMatch
        let clear = { target.exists && target.isHittable && target.frame.maxY < sheet.frame.maxY - 120 }
        for _ in 0..<10 where !clear() {
            sheet.scrollViews.firstMatch.scroll(byDeltaX: 0, deltaY: -120)
        }
        // Let the scroll settle, or a click lands where the row was.
        var frame = target.frame
        _ = poll(timeout: 3) {
            defer { frame = target.frame }
            return target.frame == frame
        }
        #endif
        try waitForHittable(target, timeout: 5)
    }

    private func attachScreenshot(_ name: String) {
        let shot = XCTAttachment(screenshot: app.screenshot())
        shot.name = name
        shot.lifetime = .keepAlways
        add(shot)
    }
}
