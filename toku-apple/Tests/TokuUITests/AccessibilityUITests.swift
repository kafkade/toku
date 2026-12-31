import XCTest
#if os(macOS)
import AppKit
#endif

/// N-07 accessibility baseline (#279): Xcode's accessibility audit (the checks of Accessibility
/// Inspector: element descriptions, contrast, hit regions, clipped text, Dynamic Type, traits)
/// on every main screen of the iPhone and Mac app, over the demo fixture. Issues the app can't
/// fix (they come from system controls) are allowed one by one in `isSystemIssue`, each with
/// its reason; anything else fails with the element and the issue.
///
/// Its verdicts vary from run to run, so CI runs the two audits nightly and by hand, never to
/// decide on a pull request, and counts only what two attempts report (docs/ci-ui-tests.md). A new
/// audit test must be added to `test-app.sh` and to the *Accessibility audits* steps.
final class AccessibilityUITests: TokuUITestCase {
    override func tearDownWithError() throws {
        app?.terminate()
    }

    @MainActor
    func testMainScreensPassTheAccessibilityAudit() throws {
        #if os(macOS)
        // The Mac's table reports every row it has loaded, on screen or not. With all 129 books
        // the audit spent half an hour on CI looking up rows it then set aside as off-screen.
        makeApp("a11y", fixture: "demo-small")
        #else
        makeApp("a11y")
        #endif
        app.launch()
        try auditScreens()
        #if os(iOS)
        // The list layout (a launch argument pins the layout, so it gets its own launch).
        app.terminate()
        makeApp("a11y-list", pinLayout: false)
        app.launchArguments += ["-library.layout", "list"]
        app.launch()
        try openLibrary()
        try waitFor(element("library.list"))
        try waitFor(element("book.Dune"))
        try audit("library list")
        #endif
    }

    #if os(iOS)
    /// The same screens at the largest accessibility text size: text reflows instead of being
    /// clipped, and controls stay reachable.
    @MainActor
    func testMainScreensAtAccessibilityTextSize() throws {
        for layout in ["grid", "list"] {
            makeApp("a11y-xl-\(layout)", pinLayout: false)
            app.launchArguments += [
                "-library.layout", layout,
                "-UIPreferredContentSizeCategoryName", "UICTContentSizeCategoryAccessibilityXXXL",
            ]
            app.launch()
            try auditScreens(accessibilityTextSize: true)
            app.terminate()
        }
    }

    @MainActor
    func testStatisticsAndPrivacyTextScaleToAccessibilitySize() throws {
        var standardHeights: [String: CGFloat] = [:]
        for accessibilitySize in [false, true] {
            makeApp("a11y-stats-scaling")
            app.launchArguments += [
                "-UIPreferredContentSizeCategoryName",
                accessibilitySize
                    ? "UICTContentSizeCategoryAccessibilityXXXL" : "UICTContentSizeCategoryL",
            ]
            app.launch()
            for tab in ["Stats", "More", "Library"] {
                try waitFor(app.tabBars.buttons[tab])
                app.tabBars.buttons[tab].tap()
                let texts: [XCUIElement]
                if tab == "Library" {
                    // The audit's Dynamic Type verdict on these varies (see `isSystemIssue`).
                    try waitFor(element("library.count"))
                    texts = [element("status.want-to-read"), element("library.count")]
                } else if tab == "Stats" {
                    try waitFor(element("stats.periodFinishes"))
                    texts = statisticsScalingLabels.map {
                        app.staticTexts.matching(showing($0)).firstMatch
                    }
                } else {
                    let privacy = element("about.privacy")
                    for _ in 0..<12 where !privacy.exists { app.swipeUp() }
                    try waitFor(privacy)
                    texts = privacy.staticTexts.allElementsBoundByIndex
                    XCTAssertEqual(texts.count, 2, "Both the privacy title and body must scale")
                }
                for text in texts {
                    for _ in 0..<12 where !text.exists || !text.isHittable { app.swipeUp() }
                    try waitForHittable(text)
                    let label = text.label
                    let height = text.frame.height
                    if accessibilitySize {
                        let standard = try XCTUnwrap(standardHeights[label])
                        XCTAssertGreaterThan(
                            height, standard * 2, "\(label) must grow at accessibility text sizes")
                    } else {
                        standardHeights[label] = height
                    }
                }
            }
            app.terminate()
        }
    }

    private var statisticsScalingLabels: [String] {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .gmt
        return [
            "Finished in \(calendar.component(.year, from: Date()))", "Pages Finished",
            "Books per Month",
            "Counts finishes with a date (UTC); a reread counts each time. Books marked read without a finish date, such as imported history, count in All Time.",
            "Library",
        ]
    }
    #endif

    // MARK: - Screens

    @MainActor
    private func auditScreens(accessibilityTextSize: Bool = false) throws {
        // Reading (the iPhone's first tab; Now Reading in the Mac sidebar), then a book from it.
        #if os(macOS)
        let reading = app.descendants(matching: .any)["sidebar.reading"].firstMatch
        try waitFor(reading)
        reading.click()
        #endif
        let card = element("reading.book.Project Hail Mary")
        try waitFor(card)
        try audit("reading")
        open(card)
        #if os(macOS)
        if !element("detail.title").waitForExistence(timeout: 5) { open(card) }
        #endif
        try waitFor(element("detail.title"))
        try waitFor(element("detail.history"))
        try audit("book detail")

        // The reading sheets: Log Progress (iPhone; inline on the Mac), Abandon, and Finish.
        #if os(iOS)
        open(element("action.progress"))
        try waitFor(element("progress.value"))
        // Usually the keyboard comes up and the sheet grows with it; when it doesn't (run of
        // 2026-12-22 on the iOS 27 simulator) the sheet floats at half height (see below).
        expandSheetIfFloating()
        try audit("log progress")
        // Again with the keyboard put away, so nothing it covered goes unaudited.
        let done = element("progress.keyboardDone")
        if done.waitForExistence(timeout: 5) {
            open(done)
            try waitForGone(app.keyboards.firstMatch)
        }
        // Putting the keyboard away leaves the sheet at either height (it grew for the keyboard).
        expandSheetIfFloating()
        try waitFor(element("progress.log"))
        try audit("log progress, keyboard down")
        try cancelSheet(containing: "progress.value")
        #endif
        open(element("action.abandon"))
        try waitFor(element("abandon.note"))
        try audit("abandon")
        try cancelSheet(containing: "abandon.note")
        open(element("action.finish"))
        try waitFor(element("finish.save"))
        try audit("finish")
        try cancelSheet(containing: "finish.save")

        try openLibrary()
        try waitFor(element("library.count"))
        try audit("library")

        // A book with what a Goodreads import brings (#330): publisher, review, notes, and a
        // read count, audited where they show.
        let classic = element("book.Imported Classic")
        #if os(iOS)
        try scrollIntoView(classic)
        #else
        try waitFor(classic)
        #endif
        open(classic)
        // Only this book has a review, so it shows the click landed (on the Mac the pane
        // already shows a book's title).
        let review = element("detail.review")
        #if os(macOS)
        if !review.waitForExistence(timeout: 5) { open(classic) }
        #else
        try waitFor(element("detail.title"))
        try scrollIntoView(review)
        #endif
        try waitFor(review)
        #if os(iOS)
        // What #330 added: the review, the notes, the read count, and the publisher row. Known by
        // what they are, not by where they are: the audit scrolls the screen back to the top, so
        // its reports' frames can't be compared with frames read before it (in run 51369365429
        // the header's "Read", № and Read Again were where the review had been, and failed).
        let added = try (["detail.review", "detail.notes", "detail.readCount"].map(element)
            + [app.staticTexts.matching(showing("Penguin Classics")).firstMatch])
            .filter(\.exists)
            .reduce(into: Set<String>()) { $0.formUnion(try Self.contentKeys(of: $1)) }
        try audit("imported book detail") { issue in
            guard let element = issue.element else { return false }
            // The audit measures a label with a line break as one line, so the review's and
            // the notes' two-line text reports as clipped; the screenshot shows it in full, and
            // ImportUITests checks that the review gets the height of both lines.
            if issue.auditType == .textClipped {
                return ["detail.reviewText", "detail.note"].contains(element.identifier)
                    && element.label.contains("\n")
            }
            // Run 49955111076 audited this screen at the largest text size twice: it passed
            // after the grid launch and, after the list launch, reported Dynamic Type as partly
            // unsupported for the header (title, author, №, status, Read Again), which the
            // "book detail" audit covers and which uses only text styles. This audit is for
            // the sections #330 added, so Dynamic Type reports outside them are logged.
            if issue.auditType == .dynamicType {
                return !added.contains(Self.contentKey(element))
            }
            return false
        }
        #else
        try audit("imported book detail")
        #endif

        #if os(macOS)
        app.descendants(matching: .any)["sidebar.grid"].firstMatch.click()
        try waitFor(element("book.Dune"))
        try audit("library grid")
        #endif

        #if os(iOS)
        app.tabBars.buttons["Stats"].tap()
        #else
        app.descendants(matching: .any)["sidebar.stats"].firstMatch.click()
        #endif
        try waitFor(element("stats.periodFinishes"))
        if accessibilityTextSize {
            // At accessibility sizes the cards stack, one per row: side by side, a card is too
            // narrow and breaks its number ("1,79" / "2") and its title mid-word.
            let finishes = element("stats.periodFinishes").frame
            let pages = element("stats.periodPages").frame
            XCTAssertGreaterThanOrEqual(pages.minY, finishes.maxY, "statistics cards side by side")
        }
        #if os(iOS)
        // Run 49609462860 flags these semantic-font labels as partly unscalable, but the
        // unchanged code passes locally on iOS 26.5. Measure their actual growth in
        // testStatisticsAndPrivacyTextScaleToAccessibilitySize instead; other checks remain.
        let scalingLabels = statisticsScalingLabels
        try audit("statistics") { issue in
            issue.auditType == .dynamicType
                && issue.element.map { scalingLabels.contains($0.label) } == true
        }
        #else
        try audit("statistics")
        #endif

        #if os(iOS)
        app.tabBars.buttons["More"].tap()
        try waitFor(app.navigationBars.firstMatch)
        // System List rows: the audit reports their wrapped Label text as clipped and the
        // About rows (which switch to a stacked layout) as partly unscalable. Checked by eye
        // in the run's recording at the default and the largest sizes: every row wraps fully.
        let moreRows = [
            "Import Goodreads CSV", "Backup & Export", "Sync", "Version", "Book details and covers",
            "Open Library",
        ]
        // The section headers, for Dynamic Type only: CI run 48410506228 reported "Settings" as
        // partly unscalable at the largest size, though its screenshot shows it drawn in full at
        // that size. The same code passed in the run before, and locally the audit reported no
        // Dynamic Type issue on this screen in six audits: its verdict varies from run to run.
        let moreHeaders = ["Settings", "About"]
        // Run 49638196998 reports the same false Dynamic Type issue for the privacy text's
        // semantic fonts. The scaling test measures both its title and body at both sizes.
        let privacyLabels = element("about.privacy").staticTexts.allElementsBoundByIndex
            .map(\.label)
        try audit("more") { issue in
            guard [.textClipped, .dynamicType].contains(issue.auditType) else { return false }
            guard let element = issue.element else { return issue.auditType == .dynamicType }
            if issue.auditType == .dynamicType, moreHeaders.contains(element.label) { return true }
            if issue.auditType == .dynamicType, privacyLabels.contains(element.label) {
                return true
            }
            // The version row reads "Version, 0.4.0 (1)".
            return moreRows.contains { element.label.hasPrefix($0) }
        }
        #else
        app.descendants(matching: .any)["sidebar.import"].firstMatch.click()
        try waitFor(element("import.choose"))
        try audit("import")
        app.descendants(matching: .any)["sidebar.backup"].firstMatch.click()
        try waitFor(element("backup.create"))
        try audit("backup")
        #endif
    }

    /// Close the sheet on screen with its Cancel button (on the Mac, the window's own copy: a
    /// Touch Bar mirrors it and that copy can't be clicked).
    @MainActor
    private func cancelSheet(containing identifier: String) throws {
        #if os(macOS)
        let cancel = app.windows.firstMatch.buttons["Cancel"].firstMatch
        #else
        let cancel = app.buttons["Cancel"].firstMatch
        #endif
        try waitFor(cancel)
        open(cancel)
        #if os(macOS)
        try waitForGone(cancel)
        #else
        // The audit can leave the Cancel expectation bound to a stale snapshot: CI's tree
        // and screenshot already show the detail screen. Query the sheet's content afresh
        // and require the underlying toolbar to be usable before continuing.
        try waitFor(element("detail.more"), toBe: "hittable with \(identifier) dismissed") {
            $0.isHittable && !self.element(identifier).exists
        }
        #endif
    }

    #if os(iOS)
    /// Swipe until `element` can be tapped, then wait for the scroll to stop: a swipe keeps
    /// coasting, and a tap computed mid-scroll lands on a neighbour (at the largest text size
    /// a run opened Gödel's Proof, the card next to the one asked for).
    @MainActor
    private func scrollIntoView(_ element: XCUIElement) throws {
        for _ in 0..<10 where !element.exists || !element.isHittable { app.swipeUp() }
        var last = CGRect.null
        let settled = poll(timeout: 10) {
            guard element.exists else { return false }
            let frame = element.frame
            defer { last = frame }
            return frame == last
        }
        guard settled, element.isHittable else {
            attachTree()
            XCTFail("\(element) isn't on screen after scrolling")
            throw NSError(domain: "TokuUITests", code: 4)
        }
    }
    #endif

    // MARK: - Audit

    #if os(iOS)
    /// Wait until the app's accessibility tree answers promptly. In run 49711310237, right after
    /// a relaunch on the CI runner, one tree query took 12 s (0.45 s before the relaunch), and
    /// the audit that followed hit XCTest's own deadline ("Audit failed to complete in time").
    /// A full-tree search for the keyboard, the query that stalled, must answer within 2 s
    /// twice in a row.
    @MainActor
    private func waitForResponsiveTree(
        before screen: String, file: StaticString, line: UInt
    ) throws {
        var prompt = 0
        let responsive = poll(timeout: 60) {
            let start = Date()
            _ = app.keyboards.firstMatch.exists
            prompt = Date().timeIntervalSince(start) < 2 ? prompt + 1 : 0
            return prompt >= 2
        }
        if responsive { return }
        attachTree()
        XCTFail(
            "\(screen): the accessibility tree still answers slowly after 60 s",
            file: file, line: line)
        throw NSError(domain: "TokuUITests", code: 3)
    }
    #endif

    #if os(iOS)
    /// The audit misreads text in a floating half-height sheet as clipped or low contrast (drawn
    /// in full in its screenshot). At full height the state is the same every run, and all of
    /// the form shows.
    @MainActor
    private func expandSheetIfFloating() {
        let grabber = app.buttons["Sheet Grabber"].firstMatch
        // The grabber sits near the top of a full-height sheet, mid-screen on a half-height one.
        if grabber.exists, grabber.frame.minY > app.frame.height / 3 {
            grabber.swipeUp()
            Thread.sleep(forTimeInterval: 1)
        }
    }
    #endif

    @MainActor
    private func audit(
        _ screen: String, file: StaticString = #filePath, line: UInt = #line,
        allowing allowed: @escaping (XCUIAccessibilityAuditIssue) -> Bool = { _ in false }
    ) throws {
        // A report on one screen must not keep the next ones from being audited.
        continueAfterFailure = true
        // Let lazy rows and the (offline) cover pipeline settle, so the audit sees still cells.
        Thread.sleep(forTimeInterval: 2)
        #if os(iOS)
        try waitForResponsiveTree(before: screen, file: file, line: line)
        #endif
        var found: [String] = []
        var skipped: [String] = []
        #if os(iOS)
        let tabBar = app.tabBars.firstMatch.exists ? app.tabBars.firstMatch.frame : .null
        // Every bar: with a sheet up, the screen behind it has one too.
        let navigationBars = app.navigationBars.allElementsBoundByIndex.filter(\.exists).map(\.frame)
        let keyboard = app.keyboards.firstMatch.exists ? app.keyboards.firstMatch.frame : .null
        // Text or buttons scrolled under the tab bar or a navigation bar (their glass shows it).
        // Only bars in front: with a sheet up, the screen behind it keeps its bars (they're in
        // `navigationBars` above), and its content under them isn't the sheet's.
        let barsInFront = ([app.tabBars.firstMatch] + app.navigationBars.allElementsBoundByIndex)
            .filter { $0.exists && $0.isHittable }.map(\.frame)
        let contentUnderBars = Self.contentUnder(bars: barsInFront, in: app.windows.firstMatch)
        let searchField = app.searchFields.firstMatch
        let searchFieldHeight = searchField.exists ? searchField.frame.height : 0
        #else
        // The toolbar of the window: its title is drawn by AppKit on the toolbar's glass.
        let toolbar = app.windows.firstMatch.toolbars.firstMatch
        let tabBar = toolbar.exists ? toolbar.frame : .null
        let navigationBars: [CGRect] = []
        let keyboard = CGRect.null
        #endif
        let window = app.windows.firstMatch.exists ? app.windows.firstMatch.frame : CGRect.null
        #if os(macOS)
        // What covers content on the Mac: the detail column (content wider than its column runs
        // under it) and the Now Reading strip (rows scroll under it).
        // The book's title sits 16 points inside the detail column.
        let detailTitle = element("detail.title")
        let detailEdge = detailTitle.exists ? detailTitle.frame.minX - 16 : nil
        let strip = element("library.nowReading")
        let stripFrame = strip.exists ? strip.frame : CGRect.null
        // Scroll bars, always visible on hosted runners: text scrolled under one is measured
        // against the scroller, not its own row. (The library table no longer scrolls sideways
        // at 1024×768, #324; testLibraryTableFitsItsColumn checks that.)
        let scrollBars = app.windows.firstMatch.scrollBars.allElementsBoundByIndex
            .filter(\.exists).map(\.frame)
        // With a sheet up, the window behind it (audited on its own before) isn't the subject:
        // the sheet's own elements are known by membership, not by where they are.
        let sheet = app.sheets.firstMatch
        let inSheet: Set<String> = sheet.exists ? Self.elementKeys(in: sheet) : []
        // What each scroll view shows: content scrolled past its edge is still inside the window
        // (at 1024×768 the statistics' lower cards sit below the scroll view), so the window
        // alone can't tell what's on screen.
        let shownByScrollViews = Self.scrollViewClips(in: app.windows.firstMatch)
        #endif
        // Contrast reports to check against the text's own pixels (see below).
        var toMeasure: [(XCUIElement, AuditElement, String)] = []
        // iPhone Dynamic Type reports that must reproduce before they fail (see
        // `confirmDynamicType`).
        var dynamicTypeReports: [DynamicTypeReport] = []
        try performAudit(for: .all) {
            found.removeAll()
            skipped.removeAll()
            toMeasure.removeAll()
            dynamicTypeReports.removeAll()
        } handler: { issue in
            // Every attribute read on an `XCUIElement` is its own query to the app; an
            // `AuditElement` asks once per issue, however many of them the checks read.
            let element = issue.element.map(AuditElement.init)
            // Content scrolled outside the window can't be measured; it's audited where it shows.
            // Checked first, as it needs only the frame: most of the table's rows are off-screen.
            if Self.measuresPixels(issue.auditType), let element,
                !window.isNull, !window.contains(element.frame)
            {
                skipped.append("off-screen \(issue.auditType.rawValue): \(issue.compactDescription)")
                return true
            }
            #if os(macOS)
            if let element, !inSheet.isEmpty, !inSheet.contains(Self.key(element)) {
                skipped.append("behind the sheet \(issue.compactDescription)")
                return true
            }
            if issue.auditType == .contrast, let element,
                (detailEdge.map { element.frame.minX < $0 && element.frame.maxX > $0 } ?? false)
                    || (!stripFrame.isNull && stripFrame.intersects(element.frame))
                    || scrollBars.contains(where: { $0.intersects(element.frame) })
            {
                skipped.append("covered \(issue.compactDescription)")
                return true
            }
            if Self.measuresPixels(issue.auditType), let element,
                let shown = shownByScrollViews["\(element.frame)"],
                !shown.insetBy(dx: -1, dy: -1).contains(element.frame)
            {
                skipped.append("scrolled out of view \(issue.compactDescription)")
                return true
            }
            // The audit reports text as low contrast that measures well above 4.5:1 in the
            // screen's own pixels: on a 1× screen (the hosted runners' 1024×768) in CI run
            // 48100759301 the book's title measured 13.7:1, and "№ 0004" the same 5.3:1 as labels
            // the audit passed; on a Retina Mac (run 51230499708) the backup passphrase hint, drawn
            // in a 7.3:1 colour. The text's pixels decide, on any screen (as on the iPhone).
            if issue.auditType == .contrast, let element,
                let onScreen = issue.element, element.elementType == .staticText
            {
                toMeasure.append((onScreen, element, issue.compactDescription))
                return true
            }
            #endif
            // Content under the keyboard (a sheet focuses its field) scrolls into view when needed.
            if Self.measuresPixels(issue.auditType), let element,
                !keyboard.isNull, keyboard.intersects(element.frame)
            {
                skipped.append("under the keyboard \(issue.compactDescription)")
                return true
            }
            if Self.isSystemIssue(
                issue.auditType, element: element, tabBar: tabBar, navigationBars: navigationBars,
                window: window)
                || allowed(issue)
            {
                // Named, so a passing run shows which elements an allowance covered.
                let described = element.map(Self.describe) ?? "no element"
                skipped.append("\(issue.auditType.rawValue): \(issue.compactDescription) — \(described)")
                return true
            }
            #if os(iOS)
            // To check Dynamic Type the audit changes the app's text size and back, and iOS leaves
            // its search field squeezed: in run 51738807271 it filled its bar until the audit
            // began and was 17 points tall when its hit area was measured. A field that was tall
            // enough before the audit is; one that was already too small still fails.
            if issue.auditType == .hitRegion, let element, element.elementType == .searchField,
                searchFieldHeight >= 44, element.frame.height < searchFieldHeight
            {
                skipped.append(
                    "squeezed by the audit, \(searchFieldHeight) points tall before it: "
                        + issue.compactDescription)
                return true
            }
            // "Potentially inaccessible text" with no element: on iOS 26 and 27 that is the text
            // of content scrolled under the Liquid Glass tab bar or a navigation bar, which shows
            // through the glass and can't be attributed (library cards' titles and "Read" in run
            // 51230499708, "Finish" on book detail in run 51125280597; see the screenshots in
            // their results). With no element there is no frame to check, so on a screen with
            // content under a bar every such report is set aside (attached to the test log, not
            // failed), as `isSystemIssue` does for element-less contrast and clipping. Reports
            // with an element, and screens with nothing under a bar, still fail.
            if issue.auditType == .elementDetection, element == nil, contentUnderBars {
                skipped.append("text under a translucent bar \(issue.compactDescription) — no element")
                return true
            }
            // The iPhone audit's contrast verdicts don't hold up in the simulator: it reported
            // black text ("Page" in the Log Progress sheet) and black chips on cream at the largest
            // size, a different set each run, and "129 books" measured 5.5:1 in one run's
            // screenshot and 7.3:1 in the next. The text's own pixels decide.
            if issue.auditType == .contrast, let element, let onScreen = issue.element,
                [.staticText, .button].contains(element.elementType)
            {
                toMeasure.append((onScreen, element, issue.compactDescription))
                return true
            }
            #endif
            let described = element.map(Self.describe)
            let finding = "\(issue.auditType): \(issue.compactDescription) — \(described ?? "no element")"
            #if os(iOS)
            if issue.auditType == .dynamicType, let element, !element.identifier.isEmpty {
                dynamicTypeReports.append(
                    DynamicTypeReport(
                        identifier: element.identifier, elementType: element.elementType,
                        label: element.label, frame: element.frame, finding: finding))
                return true
            }
            #endif
            found.append(finding)
            return true
        }
        let measuredOn = "in its screenshot"
        for (onScreen, element, description) in toMeasure {
            let ratio = Self.measuredContrast(of: onScreen)
            let measured = ratio.map { String(format: "%.1f:1", $0) } ?? "unmeasured"
            if let ratio, ratio >= 4.5 {
                skipped.append("measured \(measured) \(measuredOn): \(description)")
            } else {
                found.append("contrast \(measured) (measured \(measuredOn)): \(description) — "
                    + "'\(element.label)' '\(element.value as? String ?? "")' at \(element.frame)")
            }
        }
        #if os(iOS)
        if !dynamicTypeReports.isEmpty {
            if found.isEmpty {
                let (confirmed, unconfirmed) = try confirmDynamicType(
                    dynamicTypeReports, screen: screen, file: file, line: line)
                found += confirmed
                skipped += unconfirmed.map { "not reproduced by a second audit (#334): \($0)" }
                // Visible on a passing CI run too (as an annotation), not only in the result
                // bundle, so a recurring report can still be looked into.
                for report in unconfirmed {
                    print("::warning title=Audit report not reproduced (\(screen))::"
                        + report.replacingOccurrences(of: "\n", with: " "))
                }
            } else {
                // The screen fails anyway; report these with the rest.
                found += dynamicTypeReports.map(\.finding)
            }
        }
        #endif
        if !skipped.isEmpty {
            let note = XCTAttachment(string: skipped.joined(separator: "\n"))
            note.name = "\(screen): allowed audit issues"
            note.lifetime = .keepAlways
            add(note)
        }
        if !found.isEmpty {
            // For .github/scripts/run-audits.py.
            for finding in found {
                print("AUDIT FINDING: \(screen): \(finding.replacingOccurrences(of: "\n", with: " "))")
            }
            attachTree()
            XCTFail("\(screen): \(found.count) accessibility issues\n" + found.joined(separator: "\n"),
                    file: file, line: line)
        }
    }

    /// `performAccessibilityAudit`, tried again when the audit itself runs out of time (error
    /// -56, "Audit failed to complete in time": the audit service on a loaded runner, not the
    /// app; runs 49711310237 and 50548741445). `reset` clears what a partial attempt collected.
    @MainActor
    private func performAudit(
        for types: XCUIAccessibilityAuditType, reset: () -> Void,
        handler: @escaping (XCUIAccessibilityAuditIssue) throws -> Bool
    ) throws {
        let attempts = 3
        for attempt in 1...attempts {
            reset()
            do {
                try app.performAccessibilityAudit(for: types, handler)
                return
            } catch let error as NSError
                where error.domain == "com.apple.xcode.xctest.accessibilityAudit"
                && error.code == -56 && attempt < attempts
            {
                Thread.sleep(forTimeInterval: 5)
            }
        }
    }

    #if os(iOS)
    /// Splits iPhone Dynamic Type reports into those that reproduce and those that don't. On the
    /// CI simulator the audit's Dynamic Type verdict varies with no code change (#334: 39 of the
    /// 40 failing audit reports in runs from Dec 9 to 19, 2026, on a different screen each run;
    /// the same chips passed the grid audit and failed the list audit minutes apart in run
    /// 50533312812). A report stands unless a second Dynamic Type audit of the same screen no
    /// longer reports its element, and that element is still the only one with its identifier,
    /// in the same place (`DynamicTypeReport.reproduces`). Persistent layout bugs, like the
    /// statistics cards fixed in #331, report every time and still fail.
    @MainActor
    private func confirmDynamicType(
        _ reports: [DynamicTypeReport], screen: String, file: StaticString, line: UInt
    ) throws -> (confirmed: [String], unconfirmed: [String]) {
        Thread.sleep(forTimeInterval: 2)
        try waitForResponsiveTree(before: screen, file: file, line: line)
        var reportedAgain: Set<String> = []
        var unattributed = false
        try performAudit(for: .dynamicType) {
            reportedAgain.removeAll()
            unattributed = false
        } handler: { issue in
            // A report the second audit can't tie to an identifier could be any element.
            if let identifier = issue.element?.identifier, !identifier.isEmpty {
                reportedAgain.insert(identifier)
            } else {
                unattributed = true
            }
            return true
        }
        var confirmed: [String] = []
        var unconfirmed: [String] = []
        for report in reports {
            // The identifier property itself: `matching(identifier:)` also matches labels,
            // titles, and values.
            let matches = app.descendants(matching: .any)
                .matching(NSPredicate(format: "identifier == %@", report.identifier))
            let count = matches.count
            let now = count == 1 ? matches.firstMatch : nil
            let sameElement = now.map {
                $0.elementType == report.elementType && $0.label == report.label
            } ?? false
            let reproduces = report.reproduces(
                matchCount: count, frameNow: now?.frame, sameElement: sameElement,
                reportedAgain: reportedAgain.contains(report.identifier),
                unattributedReports: unattributed)
            if reproduces { confirmed.append(report.finding) } else { unconfirmed.append(report.finding) }
        }
        return (confirmed, unconfirmed)
    }
    #endif

    /// Issues that belong to system-drawn controls, not to the app. Keep this list short and
    /// explain each entry.
    #if os(macOS)
    /// The contrast of an element's text as drawn: its most common colour is the background,
    /// and the pixel farthest from it in luminance is the text (WCAG relative luminance).
    private static func measuredContrast(of element: XCUIElement) -> Double? {
        guard element.exists, let tiff = element.screenshot().image.tiffRepresentation,
            let bitmap = NSBitmapImageRep(data: tiff)
        else { return nil }
        func luminance(_ color: NSColor) -> Double {
            guard let c = color.usingColorSpace(.sRGB) else { return 0 }
            func channel(_ v: CGFloat) -> Double {
                let v = Double(v)
                return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * channel(c.redComponent) + 0.7152 * channel(c.greenComponent)
                + 0.0722 * channel(c.blueComponent)
        }
        var counts: [Int: Int] = [:]
        var luminances: [Int: Double] = [:]
        for y in 0..<bitmap.pixelsHigh {
            for x in 0..<bitmap.pixelsWide {
                guard let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
                let key = Int(color.redComponent * 255) << 16 | Int(color.greenComponent * 255) << 8
                    | Int(color.blueComponent * 255)
                counts[key, default: 0] += 1
                if luminances[key] == nil { luminances[key] = luminance(color) }
            }
        }
        guard let background = counts.max(by: { $0.value < $1.value })?.key,
            let backgroundLuminance = luminances[background]
        else { return nil }
        let ratios = luminances.values.map {
            (max($0, backgroundLuminance) + 0.05) / (min($0, backgroundLuminance) + 0.05)
        }
        return ratios.max()
    }

    /// Every element under `root`, by type, identifier, label, and frame.
    private static func elementKeys(in root: XCUIElement) -> Set<String> {
        guard let snapshot = try? root.snapshot() else { return [] }
        var keys: Set<String> = []
        var stack: [XCUIElementSnapshot] = [snapshot]
        while let next = stack.popLast() {
            keys.insert(key(next))
            stack.append(contentsOf: next.children)
        }
        return keys
    }

    /// Every element inside a scroll view under `root`, keyed by its frame (one query per issue,
    /// where type, identifier, and label would be four), with the part of the screen its scroll
    /// views show (the intersection of their frames).
    private static func scrollViewClips(in root: XCUIElement) -> [String: CGRect] {
        guard root.exists, let snapshot = try? root.snapshot() else { return [:] }
        var clips: [String: CGRect] = [:]
        var stack: [(XCUIElementSnapshot, CGRect?)] = [(snapshot, nil)]
        while let item = stack.popLast() {
            let (next, shown) = item
            if let shown { clips["\(next.frame)"] = shown }
            let clip = next.elementType == .scrollView
                ? (shown ?? next.frame).intersection(next.frame) : shown
            stack.append(contentsOf: next.children.map { ($0, clip) })
        }
        return clips
    }

    private static func key(_ e: XCUIElementAttributes) -> String {
        "\(e.elementType.rawValue)|\(e.identifier)|\(e.label)|\(e.frame)"
    }

    private static func key(_ e: AuditElement) -> String {
        "\(e.elementType.rawValue)|\(e.identifier)|\(e.label)|\(e.frame)"
    }
    #endif

    #if os(iOS)
    /// `root` and everything in it, by type, identifier, and label (not frame, which scrolling
    /// changes).
    private static func contentKeys(of root: XCUIElement) throws -> Set<String> {
        var keys: Set<String> = []
        var stack: [XCUIElementSnapshot] = [try root.snapshot()]
        while let next = stack.popLast() {
            keys.insert(contentKey(next))
            stack.append(contentsOf: next.children)
        }
        return keys
    }

    private static func contentKey(_ e: XCUIElementAttributes) -> String {
        "\(e.elementType.rawValue)|\(e.identifier)|\(e.label)"
    }

    /// Whether any text or button outside the bars themselves overlaps one of `bars`: content
    /// scrolled under the glass. One snapshot, not a query per element (the library has
    /// hundreds).
    private static func contentUnder(bars: [CGRect], in root: XCUIElement) -> Bool {
        guard !bars.isEmpty, root.exists, let snapshot = try? root.snapshot() else { return false }
        var stack: [XCUIElementSnapshot] = [snapshot]
        while let next = stack.popLast() {
            // The bars' own buttons and titles sit on them by design.
            if [.tabBar, .navigationBar].contains(next.elementType) { continue }
            if [.staticText, .button].contains(next.elementType),
                bars.contains(where: { $0.intersects(next.frame) })
            {
                return true
            }
            stack.append(contentsOf: next.children)
        }
        return false
    }

    /// The contrast of an element's text as drawn: its most common colour is the background,
    /// and the pixel farthest from it in luminance is the text (WCAG relative luminance).
    /// (The Mac's version reads the screenshot through `NSBitmapImageRep`.)
    private static func measuredContrast(of element: XCUIElement) -> Double? {
        guard element.exists, let image = element.screenshot().image.cgImage,
            let sRGB = CGColorSpace(name: CGColorSpace.sRGB) else {
            return nil
        }
        let width = image.width, height = image.height
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: sRGB,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue)
            else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard drawn else { return nil }
        func luminance(_ rgb: Int) -> Double {
            func channel(_ byte: Int) -> Double {
                let v = Double(byte) / 255
                return v <= 0.03928 ? v / 12.92 : pow((v + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * channel(rgb >> 16 & 0xFF) + 0.7152 * channel(rgb >> 8 & 0xFF)
                + 0.0722 * channel(rgb & 0xFF)
        }
        var counts: [Int: Int] = [:]
        for offset in stride(from: 0, to: pixels.count, by: 4) {
            let rgb = Int(pixels[offset]) << 16 | Int(pixels[offset + 1]) << 8 | Int(pixels[offset + 2])
            counts[rgb, default: 0] += 1
        }
        guard let background = counts.max(by: { $0.value < $1.value })?.key else { return nil }
        let backgroundLuminance = luminance(background)
        return counts.keys.map { luminance($0) }.map {
            (max($0, backgroundLuminance) + 0.05) / (min($0, backgroundLuminance) + 0.05)
        }.max()
    }
    #endif

    /// Audits that read pixels, which content outside the window doesn't have.
    private static func measuresPixels(_ type: XCUIAccessibilityAuditType) -> Bool {
        #if os(iOS)
        return [.contrast, .textClipped].contains(type)
        #else
        return type == .contrast
        #endif
    }

    private static func describe(_ e: AuditElement) -> String {
        "\(e.elementType.rawValue) '\(e.identifier)' '\(e.label)' '\(e.value as? String ?? "")' "
            + "at \(e.frame)"
    }

    private static func isSystemIssue(
        _ auditType: XCUIAccessibilityAuditType, element: AuditElement?, tabBar: CGRect,
        navigationBars: [CGRect] = [], window: CGRect = .null
    ) -> Bool {
        #if os(iOS)
        guard let element else {
            // Contrast and clipping reported for content the audit can't resolve to an element:
            // on iOS 26 that is content scrolled under the Liquid Glass tab bar (see below).
            // They're attached to the test log, not failed.
            return [.contrast, .textClipped].contains(auditType)
        }
        // A sheet's Cancel and Done are system bar buttons on the navigation bar's glass; the
        // bar sizes them itself (they don't grow past its height). At the largest text size the
        // audit reports the sheet's Cancel as clipped; its screenshot shows it in full.
        if [.contrast, .dynamicType, .textClipped].contains(auditType),
            element.elementType == .button,
            navigationBars.contains(where: { $0.insetBy(dx: -1, dy: -1).contains(element.frame) })
        {
            return true
        }
        // The system search field truncates its own prompt at the largest text sizes.
        if auditType == .textClipped, element.elementType == .searchField { return true }
        // The library's status chips and book count use text styles only, and they scale:
        // `testStatisticsAndPrivacyTextScaleToAccessibilitySize` measures them at both sizes.
        // The audit's Dynamic Type verdict on them varies with no code change (#334): run
        // 50533312812 passed them in the grid at the default size, then failed the same chips in
        // the list a step later; run 49901955865 (main) failed them at the largest size.
        if auditType == .dynamicType,
            element.identifier == "library.count" || element.identifier.hasPrefix("status.")
        {
            return true
        }
        // iOS 26 fades content scrolling under the Liquid Glass tab bar (the scroll edge
        // effect), so text passing beneath it measures low contrast or partly hidden. The same
        // text passes once scrolled into view.
        if [.contrast, .dynamicType, .textClipped].contains(auditType),
            !tabBar.isNull, element.frame.maxY > tabBar.minY - 40
        {
            return true
        }
        return false
        #else
        // A parent/child mismatch the audit can't attach to an element is logged, not failed.
        guard let element else { return auditType == .parentChild }
        let text = element.label.isEmpty ? (element.value as? String ?? "") : element.label
        // Hosted runners mirror the screen in a simulated Touch Bar; it is the system's.
        if element.elementType == .touchBar { return true }
        // The window's title-bar buttons (close, minimize, zoom) are an AppKit group whose
        // children the audit reports as mismatched; seen on 1024×768 runners.
        if auditType == .parentChild, element.elementType == .group,
            element.identifier.isEmpty, text.isEmpty,
            !window.isNull, element.frame.minY < window.minY + 40
        {
            return true
        }
        // AppKit's toolbar menu buttons report no action of their own (the menu is the action).
        if auditType == .action, element.elementType == .menuButton,
            ["detail.more", "library.filter", "library.sort"].contains(element.identifier)
        {
            return true
        }
        // AppKit's own containers (split-view panes, the sidebar's outline group rows, a lazy
        // grid's cells) have no description of their own; SwiftUI can't give them one.
        if auditType == .sufficientElementDescription,
            [.group, .other].contains(element.elementType),
            element.identifier.isEmpty, text.isEmpty
        {
            return true
        }
        // The table's title cells combine a (hidden) cover and the title into one element, and
        // the audit measures it over the whole cell; the title is near-black on white (checked in
        // the run's recording).
        if auditType == .contrast, element.identifier.hasPrefix("book."),
            element.elementType == .staticText
        {
            return true
        }
        // A text element with no text has nothing to read; the window title is AppKit's, drawn
        // on the toolbar's glass (`tabBar` holds the toolbar's frame on the Mac).
        if auditType == .contrast, element.elementType == .staticText,
            text.isEmpty || (!tabBar.isNull && tabBar.intersects(element.frame))
        {
            return true
        }
        return false
        #endif
    }
}

/// An audit issue's element, each attribute read from the app at most once: every read on an
/// `XCUIElement` is a query to the app. (A snapshot reads them in one query, but copies the
/// element's whole subtree, and on the Mac many issues belong to containers holding most of the
/// window.)
/// A Dynamic Type report from the first audit of a screen, captured while its element was on
/// screen (`AuditElement` reads lazily).
struct DynamicTypeReport {
    let identifier: String
    let elementType: XCUIElement.ElementType
    let label: String
    let frame: CGRect
    let finding: String

    /// Whether the report stands after a second Dynamic Type audit. It is dropped only when that
    /// audit is known to be about the same element: exactly one element still has the identifier
    /// (book cards' identifiers come from titles, which can repeat), with the same type and
    /// label (`sameElement`), and it hasn't moved; and every report of the second audit names an
    /// identifier. Anything else keeps the report.
    func reproduces(
        matchCount: Int, frameNow: CGRect?, sameElement: Bool, reportedAgain: Bool,
        unattributedReports: Bool
    ) -> Bool {
        if reportedAgain || unattributedReports { return true }
        guard matchCount == 1, sameElement, let frameNow else { return true }
        return abs(frameNow.minX - frame.minX) > 1 || abs(frameNow.minY - frame.minY) > 1
            || abs(frameNow.width - frame.width) > 1 || abs(frameNow.height - frame.height) > 1
    }
}

/// The rule that lets a Dynamic Type report go unconfirmed (no app launch).
final class DynamicTypeReportTests: XCTestCase {
    private let report = DynamicTypeReport(
        identifier: "status.read", elementType: .button, label: "Read",
        frame: CGRect(x: 16, y: 243, width: 63, height: 32), finding: "dynamicType: status.read")

    func testOnlyAnUnrepeatedReportOfTheSameUnmovedElementIsDropped() {
        XCTAssertFalse(
            report.reproduces(
                matchCount: 1, frameNow: report.frame.offsetBy(dx: 0.5, dy: 0),
                sameElement: true, reportedAgain: false, unattributedReports: false))
    }

    func testAReportRepeatedByTheSecondAuditStands() {
        XCTAssertTrue(
            report.reproduces(
                matchCount: 1, frameNow: report.frame, sameElement: true, reportedAgain: true,
                unattributedReports: false))
    }

    func testAReportStandsWhenItsElementIsAmbiguousGoneOrMoved() {
        // Two elements share the identifier (two books with one title).
        XCTAssertTrue(
            report.reproduces(
                matchCount: 2, frameNow: nil, sameElement: true, reportedAgain: false, unattributedReports: false))
        // The element left the screen between the audits.
        XCTAssertTrue(
            report.reproduces(
                matchCount: 0, frameNow: nil, sameElement: true, reportedAgain: false, unattributedReports: false))
        // It moved (scrolled or relaid out), so the second audit saw another layout.
        XCTAssertTrue(
            report.reproduces(
                matchCount: 1, frameNow: report.frame.offsetBy(dx: 0, dy: 40),
                sameElement: true, reportedAgain: false, unattributedReports: false))
    }

    func testAReportStandsWhenAnotherElementTookTheSamePlace() {
        // Same identifier and frame, but a different element (type or label changed).
        XCTAssertTrue(
            report.reproduces(
                matchCount: 1, frameNow: report.frame, sameElement: false, reportedAgain: false,
                unattributedReports: false))
    }

    /// A second-audit report without an element, or whose element has no identifier.
    func testAReportStandsWhenTheSecondAuditCantNameAnElement() {
        XCTAssertTrue(
            report.reproduces(
                matchCount: 1, frameNow: report.frame, sameElement: true, reportedAgain: false,
                unattributedReports: true))
    }
}

/// An audited element's attributes, read together in one snapshot: reading them one by one from an
/// `XCUIElement` searches the app's whole tree for it each time.
private final class AuditElement {
    private let element: XCUIElement
    init(_ element: XCUIElement) { self.element = element }
    /// Nil when the element can't be resolved any more; its attributes are then asked for one by
    /// one, as XCTest reports that failure itself.
    private lazy var snapshot: XCUIElementSnapshot? = try? element.snapshot()
    lazy var frame: CGRect = snapshot?.frame ?? element.frame
    lazy var elementType: XCUIElement.ElementType = snapshot?.elementType ?? element.elementType
    lazy var identifier: String = snapshot?.identifier ?? element.identifier
    lazy var label: String = snapshot?.label ?? element.label
    lazy var value: Any? = snapshot.map(\.value) ?? element.value
}
