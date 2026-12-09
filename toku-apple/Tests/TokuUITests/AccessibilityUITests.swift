import XCTest
#if os(macOS)
import AppKit
#endif

/// N-07 accessibility baseline (#279): Xcode's accessibility audit (the checks of Accessibility
/// Inspector: element descriptions, contrast, hit regions, clipped text, Dynamic Type, traits)
/// on every main screen of the iPhone and Mac app, over the demo fixture. Issues the app can't
/// fix (they come from system controls) are allowed one by one in `isSystemIssue`, each with
/// its reason; anything else fails with the element and the issue.
final class AccessibilityUITests: TokuUITestCase {
    override func tearDownWithError() throws {
        app?.terminate()
    }

    @MainActor
    func testMainScreensPassTheAccessibilityAudit() throws {
        makeApp("a11y")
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
            try auditScreens()
            app.terminate()
        }
    }
    #endif

    // MARK: - Screens

    @MainActor
    private func auditScreens() throws {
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
        try audit("log progress")
        // Again with the keyboard put away, so nothing it covered goes unaudited.
        let done = element("progress.keyboardDone")
        if done.waitForExistence(timeout: 5) {
            open(done)
            try waitForGone(app.keyboards.firstMatch)
        }
        try waitFor(element("progress.log"))
        try audit("log progress, keyboard down")
        try cancelSheet()
        #endif
        open(element("action.abandon"))
        try waitFor(element("abandon.note"))
        try audit("abandon")
        try cancelSheet()
        open(element("action.finish"))
        try waitFor(element("finish.save"))
        try audit("finish")
        try cancelSheet()

        try openLibrary()
        try waitFor(element("library.count"))
        try audit("library")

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
        try audit("statistics")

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
        try audit("more") { issue in
            guard [.textClipped, .dynamicType].contains(issue.auditType) else { return false }
            guard let element = issue.element else { return issue.auditType == .dynamicType }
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
    private func cancelSheet() throws {
        #if os(macOS)
        let cancel = app.windows.firstMatch.buttons["Cancel"].firstMatch
        #else
        let cancel = app.buttons["Cancel"].firstMatch
        #endif
        try waitFor(cancel)
        open(cancel)
        try waitForGone(cancel)
    }

    // MARK: - Audit

    @MainActor
    private func audit(
        _ screen: String, file: StaticString = #filePath, line: UInt = #line,
        allowing allowed: @escaping (XCUIAccessibilityAuditIssue) -> Bool = { _ in false }
    ) throws {
        // Let lazy rows and the (offline) cover pipeline settle, so the audit sees still cells.
        Thread.sleep(forTimeInterval: 2)
        var found: [String] = []
        var skipped: [String] = []
        #if os(iOS)
        let tabBar = app.tabBars.firstMatch.exists ? app.tabBars.firstMatch.frame : .null
        let bar = app.navigationBars.firstMatch
        let navigationBar = bar.exists ? bar.frame : CGRect.null
        let keyboard = app.keyboards.firstMatch.exists ? app.keyboards.firstMatch.frame : .null
        #else
        // The toolbar of the window: its title is drawn by AppKit on the toolbar's glass.
        let toolbar = app.windows.firstMatch.toolbars.firstMatch
        let tabBar = toolbar.exists ? toolbar.frame : .null
        let navigationBar = CGRect.null
        let keyboard = CGRect.null
        #endif
        let window = app.windows.firstMatch.exists ? app.windows.firstMatch.frame : CGRect.null
        #if os(macOS)
        // What covers content on the Mac: the detail column (a table wider than its column runs
        // under it) and the Now Reading strip (rows scroll under it).
        // The book's title sits 16 points inside the detail column.
        let detailTitle = element("detail.title")
        let detailEdge = detailTitle.exists ? detailTitle.frame.minX - 16 : nil
        let strip = element("library.nowReading")
        let stripFrame = strip.exists ? strip.frame : CGRect.null
        // Scroll bars, always visible on hosted runners: a row scrolled under one (the table is
        // wider than its column at 1024×768) is measured against the scroller, not its own row.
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
        // Contrast reports to check against the text's own pixels (see below).
        var toMeasure: [(XCUIElement, String)] = []
        #endif
        try app.performAccessibilityAudit(for: .all) { issue in
            #if os(macOS)
            if let element = issue.element, !inSheet.isEmpty,
                !inSheet.contains(Self.key(element))
            {
                skipped.append("behind the sheet \(issue.compactDescription)")
                return true
            }
            if issue.auditType == .contrast, let element = issue.element,
                (detailEdge.map { element.frame.minX < $0 && element.frame.maxX > $0 } ?? false)
                    || (!stripFrame.isNull && stripFrame.intersects(element.frame))
                    || scrollBars.contains(where: { $0.intersects(element.frame) })
            {
                skipped.append("covered \(issue.compactDescription)")
                return true
            }
            if Self.measuresPixels(issue.auditType), let element = issue.element,
                let shown = shownByScrollViews[Self.key(element)],
                !shown.insetBy(dx: -1, dy: -1).contains(element.frame)
            {
                skipped.append("scrolled out of view \(issue.compactDescription)")
                return true
            }
            // On a 1× screen (the hosted runners' 1024×768), the audit reports text as low
            // contrast that measures well above 4.5:1 in the runner's own screenshots: in CI run
            // 48100759301 the book's title measured 13.7:1, and "№ 0004" measured the same 5.3:1
            // as labels the audit passed. There the text's pixels decide; Retina screens keep the
            // audit's verdict.
            if issue.auditType == .contrast, Self.isOneXScreen, let element = issue.element,
                element.elementType == .staticText
            {
                toMeasure.append((element, issue.compactDescription))
                return true
            }
            #endif
            // Content scrolled outside the window can't be measured; it's audited where it shows.
            if Self.measuresPixels(issue.auditType), let element = issue.element,
                !window.isNull, !window.contains(element.frame)
            {
                skipped.append("off-screen \(issue.auditType.rawValue): \(issue.compactDescription)")
                return true
            }
            // Content under the keyboard (a sheet focuses its field) scrolls into view when needed.
            if Self.measuresPixels(issue.auditType), let element = issue.element,
                !keyboard.isNull, keyboard.intersects(element.frame)
            {
                skipped.append("under the keyboard \(issue.compactDescription)")
                return true
            }
            if Self.isSystemIssue(
                issue, tabBar: tabBar, navigationBar: navigationBar, window: window)
                || allowed(issue)
            {
                skipped.append("\(issue.auditType.rawValue): \(issue.compactDescription)")
                return true
            }
            let element = issue.element.map {
                "\($0.elementType.rawValue) '\($0.identifier)' '\($0.label)' "
                    + "'\($0.value as? String ?? "")' at \($0.frame)"
            }
            found.append("\(issue.auditType): \(issue.compactDescription) — \(element ?? "no element")")
            return true
        }
        #if os(macOS)
        for (element, description) in toMeasure {
            let ratio = Self.measuredContrast(of: element)
            let measured = ratio.map { String(format: "%.1f:1", $0) } ?? "unmeasured"
            if let ratio, ratio >= 4.5 {
                skipped.append("measured \(measured) on a 1× screen: \(description)")
            } else {
                found.append("contrast \(measured) (measured on a 1× screen): \(description) — "
                    + "'\(element.label)' '\(element.value as? String ?? "")' at \(element.frame)")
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
            attachTree()
            XCTFail("\(screen): \(found.count) accessibility issues\n" + found.joined(separator: "\n"),
                    file: file, line: line)
        }
    }

    /// Issues that belong to system-drawn controls, not to the app. Keep this list short and
    /// explain each entry.
    #if os(macOS)
    private static var isOneXScreen: Bool { (NSScreen.main?.backingScaleFactor ?? 2) < 2 }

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

    /// Every element inside a scroll view under `root`, keyed like `key(_:)`, with the part of the
    /// screen its scroll views show (the intersection of their frames).
    private static func scrollViewClips(in root: XCUIElement) -> [String: CGRect] {
        guard root.exists, let snapshot = try? root.snapshot() else { return [:] }
        var clips: [String: CGRect] = [:]
        var stack: [(XCUIElementSnapshot, CGRect?)] = [(snapshot, nil)]
        while let item = stack.popLast() {
            let (next, shown) = item
            if let shown { clips[key(next)] = shown }
            let clip = next.elementType == .scrollView
                ? (shown ?? next.frame).intersection(next.frame) : shown
            stack.append(contentsOf: next.children.map { ($0, clip) })
        }
        return clips
    }

    private static func key(_ e: XCUIElementAttributes) -> String {
        "\(e.elementType.rawValue)|\(e.identifier)|\(e.label)|\(e.frame)"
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

    private static func isSystemIssue(
        _ issue: XCUIAccessibilityAuditIssue, tabBar: CGRect, navigationBar: CGRect = .null,
        window: CGRect = .null
    ) -> Bool {
        #if os(iOS)
        guard let element = issue.element else {
            // Contrast and clipping reported for content the audit can't resolve to an element:
            // on iOS 26 that is content scrolled under the Liquid Glass tab bar (see below).
            // They're attached to the test log, not failed.
            return [.contrast, .textClipped].contains(issue.auditType)
        }
        // A sheet's Cancel and Done are system bar buttons on the navigation bar's glass; the
        // bar sizes them itself (they don't grow past its height).
        if [.contrast, .dynamicType].contains(issue.auditType), element.elementType == .button,
            navigationBar.contains(element.frame)
        {
            return true
        }
        // The system search field truncates its own prompt at the largest text sizes.
        if issue.auditType == .textClipped, element.elementType == .searchField { return true }
        // iOS 26 fades content scrolling under the Liquid Glass tab bar (the scroll edge
        // effect), so text passing beneath it measures low contrast or partly hidden. The same
        // text passes once scrolled into view.
        if [.contrast, .dynamicType, .textClipped].contains(issue.auditType),
            !tabBar.isNull, element.frame.maxY > tabBar.minY - 40
        {
            return true
        }
        return false
        #else
        // A parent/child mismatch the audit can't attach to an element is logged, not failed.
        guard let element = issue.element else { return issue.auditType == .parentChild }
        let text = element.label.isEmpty ? (element.value as? String ?? "") : element.label
        // Hosted runners mirror the screen in a simulated Touch Bar; it is the system's.
        if element.elementType == .touchBar { return true }
        // The window's title-bar buttons (close, minimize, zoom) are an AppKit group whose
        // children the audit reports as mismatched; seen on 1024×768 runners.
        if issue.auditType == .parentChild, element.elementType == .group,
            element.identifier.isEmpty, text.isEmpty,
            !window.isNull, element.frame.minY < window.minY + 40
        {
            return true
        }
        // AppKit's toolbar menu buttons report no action of their own (the menu is the action).
        if issue.auditType == .action, element.elementType == .menuButton,
            ["detail.more", "library.filter", "library.sort"].contains(element.identifier)
        {
            return true
        }
        // AppKit's own containers (split-view panes, the sidebar's outline group rows, a lazy
        // grid's cells) have no description of their own; SwiftUI can't give them one.
        if issue.auditType == .sufficientElementDescription,
            [.group, .other].contains(element.elementType),
            element.identifier.isEmpty, text.isEmpty
        {
            return true
        }
        // The table's title cells combine a (hidden) cover and the title into one element, and
        // the audit measures it over the whole cell; the title is near-black on white (checked in
        // the run's recording).
        if issue.auditType == .contrast, element.identifier.hasPrefix("book."),
            element.elementType == .staticText
        {
            return true
        }
        // A text element with no text has nothing to read; the window title is AppKit's, drawn
        // on the toolbar's glass (`tabBar` holds the toolbar's frame on the Mac).
        if issue.auditType == .contrast, element.elementType == .staticText,
            text.isEmpty || (!tabBar.isNull && tabBar.intersects(element.frame))
        {
            return true
        }
        return false
        #endif
    }
}
