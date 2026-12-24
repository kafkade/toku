import XCTest

/// Back up and restore (R-12) on iPhone and Mac, offline: an encrypted backup of the demo
/// library, a change, then a restore that refuses a wrong passphrase and puts the backed-up
/// library back. Debug builds keep the files in the test library (`testFolder`) instead of
/// showing the system's save panel and file picker; those are checked by hand.
final class BackupUITests: TokuUITestCase {
    private let passphrase = "a long enough passphrase"

    override func tearDownWithError() throws {
        app?.terminate()
    }

    @MainActor
    func testBackUpChangeAndRestore() throws {
        makeApp("backup", stub: "fixture")
        app.launch()
        try openLibrary()
        try waitForLibrary(count: "129 books")

        // Back up with a passphrase and save it.
        try openBackup()
        try type(passphrase, intoSecure: "backup.passphrase")
        try type(passphrase, intoSecure: "backup.confirmPassphrase")
        try tap("backup.create")
        try waitFor(inWindow("backup.ready"))
        try tap("backup.save")
        try waitFor(inWindow("backup.saved"))
        try tap("backup.done")

        // Change the library: add Cabal.
        try openLibrary()
        try startAdding()
        try typeISBN("9780002235730")
        try waitFor(inWindow("add.preview.title"))
        open(inWindow("add.confirm"))
        try waitForAddScreenToClose()
        try openLibrary()
        try waitForLibrary(count: "130 books")

        // Restore: a wrong passphrase is refused, the right one restores.
        try openBackup()
        try tap("restore.choose")
        try type("not the passphrase", intoSecure: "restore.passphrase")
        try tap("restore.unlock")
        try waitFor(inWindow("restore.error"))
        try type(passphrase, intoSecure: "restore.passphrase")
        try tap("restore.unlock")
        try waitFor(
            allInWindow("restore.summary").matching(
                NSPredicate(format: "label BEGINSWITH '130 books' OR value BEGINSWITH '130 books'")
            ).firstMatch)
        try tap("restore.confirm")
        #if os(iOS)
        // The tabs start over with the restored library; an alert confirms it.
        let ok = app.alerts["Library Restored"].buttons.firstMatch
        try waitFor(ok)
        ok.tap()
        #else
        try waitFor(inWindow("restore.done"))
        #endif

        try openLibrary()
        try waitForLibrary(count: "129 books")
        XCTAssertFalse(element("book.Cabal").exists, "the book added after the backup is gone")
    }

    // MARK: - Helpers

    /// The backup screen: More (iPhone) or the sidebar (Mac).
    @MainActor
    private func openBackup() throws {
        #if os(iOS)
        app.tabBars.buttons["More"].tap()
        // The More tab keeps the backup screen open from an earlier visit.
        if inWindow("restore.choose").waitForExistence(timeout: 3) { return }
        let entry = app.descendants(matching: .any)["more.backup"].firstMatch
        #else
        let entry = app.descendants(matching: .any)["sidebar.backup"].firstMatch
        #endif
        try waitFor(entry)
        open(entry)
        try waitFor(inWindow("restore.choose"))
    }

    /// Bring `identifier` on screen (the backup screen scrolls on iPhone), then tap it.
    @MainActor
    private func tap(_ identifier: String) throws {
        let target = inWindow(identifier)
        try waitFor(target)
        #if os(iOS)
        for _ in 0..<5 where !target.isHittable { app.swipeUp() }
        #endif
        try waitForHittable(target)
        open(target)
    }

    @MainActor
    private func type(_ text: String, intoSecure identifier: String) throws {
        try tap(identifier)
        try typeExactly(text, into: inWindow(identifier))
    }
}
