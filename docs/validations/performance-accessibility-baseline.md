# Validation: Performance and Accessibility Baseline (N-06, N-07)

**Status**: Passed in the iOS Simulator and on the owner's Mac (Debug app, model and first-row
timings; frame presentation not measured); on-iPhone measurement is #297
**Date**: 2026-12-07
**Issue**: [#279](https://github.com/kafkade/toku/issues/279)
**Requirements**: `docs/release-alpha.md` N-06 (responsiveness), N-07 (accessibility baseline)

## Summary

| Question | Result |
| --- | --- |
| Do library lists, search, and common actions finish in < 100 ms on 5,000 books and 50,000 progress entries? | ✅ Every measured action, from the action to the first row (or the refreshed book) on screen: 11–45 ms in the Simulator, 26–75 ms on the Mac (worst sample 80 ms). Search from the last keystroke adds the 25 ms typing pause: about 50 ms in the Simulator, 67 ms on the Mac |
| Was anything over budget? | Logging progress from a book: 81 ms on average, worst 105 ms, because the library and statistics reloads queued ahead of the book's own refresh. Now 11 ms (below). Search's typing pause was 250 ms, over the budget by itself; it is now 25 ms |
| Do the main screens pass Xcode's accessibility audit? | ✅ Yes, on iPhone (default size and the largest accessibility size) and Mac, with the exceptions listed below |
| VoiceOver labels on all controls? | ✅ Audited screens; star ratings read as one value ("4.5 stars"); icon-only buttons are labelled |
| Dynamic Type? | ✅ Rows, cards, and the Reading screen reflow at accessibility sizes; no fixed font sizes remain |
| No meaning by colour alone? | ✅ Status is always a symbol and a word; ratings differ in shape; progress is written as text |

## Environment

Apple M4 Pro, macOS 27.2.1, Xcode 27.2 (build 27B52). iOS Simulator: iPhone 17 Pro, iOS 27.0
(a dedicated simulator, not shared with other apps). The app runs as a Debug build (the test
fixtures are Debug-only); the Rust core inside it is always built in release mode. Numbers from a
Debug app are an upper bound for a release build.

## The performance library

`toku_db::fixtures::create_perf_library` (FFI `toku_create_perf_library`, app
`TOKU_FIXTURE=perf`): 5,000 books and exactly 50,000 progress entries, about 1,250 authors (one
book in eight co-authored), an ISBN each, 0–3 of 40 tags, a mood tag on a quarter, ten shelves
and two smart shelves, and fifteen years of readings. About 30% read (10% of those reread),
3% reading, 3% on hold, 4% abandoned, the rest want to read. Readings never overlap, every
reading book has one open reading, and every progress entry lies inside its reading and within
the book's length (`the_perf_library_has_consistent_reading_histories`). The shape is
deterministic; ids and creation timestamps are not. It takes about 1 s to create.

## Method

Three layers, each measured on the same library:

1. **Rust core through the C ABI** (JSON encoding included), release build:
   `cargo test -p toku-ffi --release --lib perf -- --ignored --nocapture`. Median of 15 runs after
   a warm-up; asserts every median is under 100 ms.
2. **TokuKit** (FFI and Swift decoding, no UI): `PerformanceTests`, `swift test` on the Mac and
   in the app's test run on the Simulator. With `TOKU_PERF=1` it asserts the 100 ms budget.
3. **The app**, from the action to what it shows: signposts in the view models (subsystem
   `com.kafkade.toku`, category `performance`), measured by `PerformanceUITests`
   (`TEST_RUNNER_TOKU_PERF=1`) with `XCTOSSignpostMetric`, ten iterations each. XCUITest's own
   time (taps, waits) is outside the intervals. "Library Results" ends when the first row of
   the new result appears (`onAppear`), which is the closest app-side proxy for "rendered";
   frame presentation itself was not measured. A row counts only if it belongs to the new result;
   when the leading row stays the same (it won't appear again), the interval ends when the
   result is published. Search's 25 ms typing pause comes before the query and is added to the
   search figures below. During a measured action the test doesn't query the app's
   accessibility tree (on the Mac each query snapshots the table on the app's main thread: a
   first, polling version of the sort test measured 0.4–2 s for what takes 75 ms unobserved);
   it checks the result after the measurement stops. "Book Action" ends when that book's refreshed detail is published.

## Results

### Rust core (release, Mac)

| Operation | Median | Worst |
| --- | --- | --- |
| First page by title / rating / date added | 2.7 / 3.3 / 6.2 ms | 6.6 ms |
| First page by author (slowest sort) | 16 ms | 19 ms |
| Last page by title | 5.6 ms | 5.9 ms |
| Status / tag / shelf / smart-shelf filter | 1.9 / 7.3 / 3.4 / 3.2 ms | 7.8 ms |
| Search (word, prefix, author) | 1.9–2.2 ms | 2.6 ms |
| Book detail | 1.3 ms | 1.4 ms |
| Reading screen (`toku_now_reading`) | 5.0 ms | 5.4 ms |
| Statistics, all time / this year | 33 / 25 ms | 35 / 30 ms |
| Filter menus (tags and shelves with counts) | 10 ms | 11 ms |
| Cover states for a page | 1.3 ms | 1.3 ms |
| Log progress, rate, start, finish, edit, delete | 0.1 ms each | 1.6 ms |

Each page now carries its books' catalogue numbers (their place in the order added), about
1–2 ms per page over 5,000 books using the new `idx_books_added` index (V25).

### TokuKit (Mac, `swift test`)

| Call | Average |
| --- | --- |
| First page by title | 1.2 ms |
| First page by author | 8.7 ms |
| Search | 1.3 ms |
| Book detail | 0.3 ms |

### The app (iOS Simulator, Debug, ten iterations each)

| Action (signpost) | Average | Worst |
| --- | --- | --- |
| Status filter → first row of the result on screen (Library Results) | 34 ms | 36 ms |
| … of which the query and decoding (Library Query) | 22 ms | 23 ms |
| Sort by author → first row (Library Results) | 45 ms | 47 ms |
| Search → first row, after the 25 ms typing pause (Library Results) | 25 ms | 26 ms |
| Open a book (Book Detail) | 29 ms | 29 ms |
| Statistics, switching period (Stats) | 45 ms | 48 ms |
| Log progress → that book's refreshed detail (Book Action) | 11 ms | 12 ms |
| Log progress, before the refresh-order fix | 81 ms | 105 ms |

### The app (Mac, Debug, ten iterations each)

| Action (signpost) | Average | Worst |
| --- | --- | --- |
| Status filter → first row of the result on screen (Library Results) | 63 ms | 71 ms |
| … of which the query and decoding (Library Query) | 5 ms | 6 ms |
| Sort by author (column header) → first row (Library Results) | 75 ms | 80 ms |
| Search → first row, after the 25 ms typing pause (Library Results) | 42 ms | 46 ms |
| Open a book (Book Detail) | 60 ms | 62 ms |
| Statistics, switching period (Stats) | 56 ms | 69 ms |
| Log progress → that book's refreshed detail (Book Action) | 26 ms | 33 ms |

On the Mac the query is a few milliseconds; most of each figure is the table and the detail pane
drawing (in a Debug build).

## Changes made for N-06

- **A book's own screen refreshes first.** After a reading action, the book's detail reloads and
  only then do the library, Reading, and statistics refresh; before, they queued ahead of it on
  the single database owner (N-08).
- **Statistics are computed only while shown.** Edits elsewhere mark them stale; the screen
  recomputes when it appears. While shown, requests coalesce into at most one follow-up.
- **The Reading screen is one small query** (`toku_now_reading`), not a detail load per book
  (110 ms → 5 ms on 150 books being read).
- **The next page loads from a set of the last 20 rows' ids**, not a search of every loaded row
  on each row's appearance.
- **Search waits 25 ms for typing to settle** (was 250 ms); a search costs a few milliseconds.

## Accessibility (N-07)

`AccessibilityUITests` runs `performAccessibilityAudit` (all audit types: element
descriptions, contrast, hit regions, clipped text, Dynamic Type, traits, actions) on every main
screen with every test run: Reading, a book being read, its Log Progress (iPhone), Abandon, and
Finish sheets, the library (grid and list on iPhone, table and grid on Mac), statistics, More
(iPhone), Import and Backup (Mac). On iPhone it also runs at the largest accessibility text
size (Accessibility XXXL).

What the audit found and what changed:

- Status colours (green, orange, grey) and cover placeholders failed contrast. Status now uses
  Flexoki ink tones that hold 4.5:1 or better on paper, cards, and the progress wash in light
  and dark; placeholders are a neutral block with a book glyph (the title is always beside it).
- System secondary grey falls just short of 4.5:1 on warm paper; secondary text now uses a
  readable ink (`Color.readableSecondary`).
- At large sizes the library row squeezed its status word to one letter per line and the card
  text clipped; rows and cards now stack at accessibility sizes, and status is a symbol and a
  word that never truncates.
- Star ratings were read image by image; they are now one element ("4.5 stars").
- The progress stepper had no label; the delete buttons in a book's history were under 44 pt;
  the More screen's rows didn't reflow; statistics cards and the chart had no description.
- On iPhone, the book's action buttons (Log Progress, Finish, Put on Hold, Abandon) didn't
  follow Dynamic Type: their rows picked side by side or stacked with `ViewThatFits`, whose
  measured buttons the audit reported as partly unsupported. They now stack by text size
  (accessibility sizes); the Mac keeps `ViewThatFits` for its narrow book pane.

Exceptions the audit allows (each scoped to an element, a screen, or a geometry, and explained in
`AccessibilityUITests.swift`):

- iPhone: text passing under the Liquid Glass tab bar (iOS 26's scroll-edge fade), reports the
  audit can't attach to an element (contrast or clipping only; attached to the test log), the
  system search field's prompt at the largest sizes, and the More screen's list rows (checked
  in the run's recording at the default and largest sizes: they wrap fully) and, for Dynamic
  Type only, its section headers. CI run 48410506228 reported the "Settings" header as partly
  unscalable at Accessibility XXXL, but its screenshot shows the header drawn in full at that
  size; the same code passed in the run before, and six local audits reported no Dynamic Type
  issue on the screen. Allowed issues are attached to each run with the element they covered.
- iPhone: system bar buttons (Cancel, Log, Done) in a sheet's navigation bar, including the
  clipped-text report on Cancel at the largest size (drawn in full in the run's screenshot), and
  content under the keyboard (the Log Progress sheet is audited again with the keyboard put
  away, at full height: at half height the audit misreads the floating sheet's text as clipped
  or low contrast, though its screenshot shows every line in full).
- iPhone: a contrast report on a text or button is checked against its own pixels, and fails
  only if they measure below 4.5:1. In the iOS 26.5 simulator the audit's contrast verdicts
  changed from run to run: it reported black text ("Page" in the Log Progress sheet) and black
  chips on cream at the largest size, and the library's "129 books" measured 5.5:1 in one run's
  screenshot and 7.3:1 in the next.
- Mac: AppKit's containers without descriptions (split-view panes, sidebar group rows, grid
  cells), the window title on the toolbar's glass, the ⋯, filter, and sort menu buttons' action,
  the library table's combined title cells (near-black on white in the recording), text covered
  by the detail column, the Now Reading strip, or a scroll bar (on the runner, where scroll bars
  always show, the table's horizontal scroller covered "№ 0017", measured 3.5:1 against it), text
  outside the window or scrolled past the edge of its scroll view (on the 1024×768 runner, the
  statistics' Average Rating card sits below the scroll view, still inside the window), and, while
  a sheet is up, elements that aren't the sheet's (the screen behind is audited on its own).
- Mac, hosted CI runners only: the simulated Touch Bar, and the window's title-bar button group
  (a parent/child mismatch AppKit reports).
- Mac, on a 1× (non-Retina) screen only: a contrast report on a text is checked against that
  text's own pixels, and fails only if they measure below 4.5:1. On the CI runner (1024×768 at
  1×) the audit flagged the book's title, progress line, and catalogue number, which measured
  12.3:1, 12.3:1, and 5.4:1 in the runner's own screenshot (the same 5.4:1 as labels it passed).
  On Retina screens the audit's verdict stands.

The CI runner's 1× screen also found real faults, now fixed: text centred on a half point (drawn
blurred across two pixels), the book pane wider than its column in a narrow window with
always-visible scroll bars (a fixed-width progress bar, and buttons that couldn't stack), and
stacked text landing between pixels (the book pane now places each row on a whole point).

The Mac sidebar's selected row is not an exception: it once was, and it hid a real failure (the
dark scheme's light teal selection under paper text, 2.7:1). The sidebar now renders in the
light scheme, so AppKit draws the selection in deep teal (paper text about 6:1), and the audit
checks it. macOS 26 lays its sidebar glass over the teal, which lightens the rendered colour a
little.

Not audited automatically: the Add Book and Edit Book sheets (unchanged here; #318), Sync
settings, and backup on iPhone. VoiceOver focus order and keyboard operation aren't covered by the audit.

The audits are the slowest part of the iOS CI job: the Accessibility XXXL test alone takes about
4 minutes, and the whole `Apple app (iOS)` job took 42–49 minutes in December 2026 (runs
48401059630 and 48410506228) against its 60-minute timeout. A new screen in the audit needs
that headroom checked.

### Manual checks still owed

- A VoiceOver pass over Reading → Log → Abandon on a device (#297).
- Keyboard-only use of the Mac sidebar, table, and Now Reading strip (#319).

## Not covered here

- Measurements on the owner's iPhone (#297) and frame-level hitch measurements of scrolling.
- A release-optimized app build (the fixture hooks are Debug-only).
