# toku-apple

The toku app for iPhone (and iPad) and Mac: one SwiftUI target over the Rust core.
See [docs/release-alpha.md](../docs/release-alpha.md) for the alpha scope.

```text
SwiftUI views → TokuKit view models → TokuFFI (Swift) → TokuFFI.xcframework (C ABI) → toku-core / toku-db
```

## Layout

| Path | What |
|---|---|
| `project.yml` | XcodeGen spec (the `.xcodeproj` is generated, not committed) |
| `App/Shared/` | App entry point, `AppState`, library components, book detail, edit sheet, statistics, progress sheet — both platforms |
| `App/iOS/` | iPhone/iPad navigation (tabs, split view), library grid/list, barcode scanner |
| `App/macOS/` | Mac sidebar, library table and grid, menu commands |
| `App/*.entitlements` | Per-platform entitlements (see [Signing](#signing)) |
| `TokuKit/` | Swift package: `TokuKit` (FFI wrapper, models, view models), `TokuKitUI` (shared views) |
| `Tests/TokuTests/` | App unit tests (library location, `AppState`, earlier-library migration) |
| `Tests/TokuUITests/` | Launch smoke tests; browse, search, filter, detail, statistics, adding, editing and deleting, covers, Goodreads import, and backup and restore |
| `build-xcframework.sh` | Builds `build/TokuFFI.xcframework` (git-ignored) |
| `TokuWatch*/` | **Dormant** watchOS app sources (`DORMANT.md`); not in the project or CI (see below) |

There is one app target, `Toku` (bundle ID `com.kafkade.toku`), with
`supportedDestinations: [iOS, macOS]`. Platform-specific code lives in `App/iOS` and
`App/macOS` (selected with XcodeGen `destinationFilters`) or behind `#if os(...)`.

## Prerequisites

- macOS 26 with Xcode 26 or later; [XcodeGen](https://github.com/yonaskolb/XcodeGen)
  (`brew install xcodegen`)
- Rust (`rustup`); `build-xcframework.sh` installs the `aarch64-apple-ios`,
  `aarch64-apple-ios-sim`, and `aarch64-apple-darwin` targets
- Deployment targets: iOS 26, macOS 26 (Apple silicon Macs; the simulator slice is
  arm64 only)

## Build and run

```bash
cd toku-apple
./build-xcframework.sh      # Rust core with SQLCipher (CommonCrypto) for iOS, simulator, Mac
xcodegen generate
open Toku.xcodeproj         # scheme "Toku"; pick "My Mac" or an iPhone simulator
```

Re-run `./build-xcframework.sh` after changing Rust code. From the command line:

```bash
# iPhone simulator (unsigned)
xcodebuild -project Toku.xcodeproj -scheme Toku \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' build CODE_SIGNING_ALLOWED=NO
```

The library lives in `Application Support/com.kafkade.toku/library.db` inside the app
container (iOS; sandboxed Mac app). On iOS the folder uses
`completeUntilFirstUserAuthentication` file protection. Debug builds accept
`TOKU_DATA_DIR` (an absolute path, or a name resolved in the app's temporary
directory) to use another library; the UI tests use it (`TOKU_OFFER_LEGACY_MIGRATION=1`
keeps the Mac's earlier-library offer on with an override). With a bare-name
`TOKU_DATA_DIR`, Debug builds also accept `TOKU_FIXTURE=demo`, which seeds the shared demo
library (`crates/toku-db/src/fixtures.rs`) into that new, empty folder; it never touches an
existing library.

## Library and statistics (R-07, R-10)

- **Library** (iPhone grid or list; Mac table or grid): full-text search over titles,
  subtitles, descriptions, and authors (prefix match), filters by status, tag, and shelf
  (regular or smart), and sort by title, author, rating, status, pages, or date added. The
  query runs in Rust (`toku_query_books`) one page of 100 at a time; more load as you scroll.
  An empty library offers Goodreads import (and ISBN scanning on iPhone).
- **Book detail**: metadata (with the publisher), description, identifiers (ISBN, Goodreads,
  Calibre), tags, shelves, the book's review and notes (read-only, line breaks kept), reading
  sessions with Goodreads' read count when it's over one, and recent progress
  (`toku_get_book_detail`). Covers are a generated placeholder until #267.
- **Statistics**: *This year* shows dated finishes (UTC; a reread counts each time), their
  pages, and books per month; *All time* shows books marked Read and their pages, plus all
  dated finishes. These are the same numbers `toku stats` prints for the same library. Books
  imported without a read date count only in *All time* until read dates are imported (#293).

## Reading tracking (R-08)

The book screen offers only the status changes the core reading state machine allows
(`available_transitions` in `toku_get_book_detail`): **Start Reading** (Want to Read),
**Read Again** (Read), **Resume Reading** (On Hold, Abandoned), **Finish…**, **Put on Hold**,
and **Abandon**. Each reading is a session: starting opens one, finishing closes it with a
finish date, an optional half-star rating (also shown as the book's rating), and an optional
note. On Hold and Abandoned keep the reading open (resuming continues it), so they don't count
as finishes.

- **Progress** in pages, percent, or minutes, prefilled from the current reading: a quick sheet
  on iPhone (book screen, or long-press a book in the library), inline in the Mac detail pane.
- **History** on the book screen: readings with dates, rating, and note, and recent progress;
  delete a mistaken progress entry.
- **Dates are UTC days**, like the statistics: date pickers and history show UTC, and
  "today" means now.

Rejected changes (for example a finish date before the start, or a page beyond the book's page
count) come back from Rust as `TokuError.invalid` with a message the app shows as is. Across
devices, finishing a reading and deleting progress sync as session updates and progress
deletes, which other devices apply once #284 lands.

## Editing and deleting books (R-09)

**Edit** on the book screen opens a sheet with **Cancel** and **Save**: title, subtitle,
authors (each with a role; authors are listed first, and a row's ⋯ menu moves it within its
role or removes it), format, pages (or hours and minutes for an audiobook), publication date,
language, description, tags (removable chips, plus a field that suggests your other tags or
creates a new one), and shelves (checkmarks, plus a field for a new shelf; smart shelves are
listed but follow their rules). **Cancel** asks before discarding changes, including a tag or
shelf name typed but not added yet.

Saving is one call, `toku_edit_book` (`editBook(id:_:)` in TokuKit), applied in a single
transaction. Every edited field carries the value the sheet started from; if the stored value
differs (another device's change synced in meanwhile), nothing is written and the call returns
`TokuError.conflict`. The sheet then keeps your draft: fields you didn't touch take the latest
values, and each field you changed that also changed underneath offers **Keep Mine** or **Use
Theirs** before you save again. Tags and shelves are sent as changes (added, removed, joined,
left), not as whole lists, so other tags and shelves changed meanwhile survive; joining a shelf
that was deleted meanwhile is a conflict rather than a silent re-creation. Names and values are
compared byte for byte, as the Rust core does (Swift `==` treats Unicode-equivalent strings as
equal). Edits are recorded as yours, so a later import or lookup doesn't undo them.

**Delete Book** is in the book screen's ⋯ menu, in the edit sheet (on the Mac, at the leading
end of its button bar), and in the library's context menu; it always asks first. The deleted
book's screen closes (iPhone) or the detail clears (Mac, iPad).

## Adding books (R-04, R-05)

**Add Book** (iPhone: **+** in the Library, or **Add a Book** in an empty library; Mac: ⌘N,
File ▸ Add Book…, or **+** in the library toolbar) opens one screen with four ways in:

- **Scan** (iPhone): point the camera at the barcode. Only book barcodes (ISBN EAN-13) are
  taken; without a camera or camera permission, it offers typing the ISBN.
- **ISBN**: type an ISBN-10 or ISBN-13 (hyphens and a final X are fine).
- **Search**: title and/or author; each result is a work's best edition in your language, and
  books you already have are marked **In Library**.
- **Manual**: title required; subtitle, authors, format, pages (or hours and minutes for an
  audiobook), ISBNs, and status optional. Works offline.

An ISBN you already have (in either form) opens your copy right away, without going online.
Otherwise the preview shows that edition with its cover (title, authors, pages, language,
publisher, date, ISBNs). Choose **Want to Read**, **Reading**,
or **Read** and the format, then **Add to Library**, or **Edit Details…** to correct it first
(what you change is recorded as your own edit). The added book opens. Offline, or when Open
Library can't answer, the screen says so (no error dialog) and offers **Enter Manually** with
the ISBN filled in.

Debug builds' UI tests answer lookups from canned data (`TOKU_METADATA_STUB=fixture|offline`,
only with a throwaway `toku-uitest-*` `TOKU_DATA_DIR`); Release builds don't contain it.
Scanning with a real camera is checked by hand on a device (#297).

### TokuKit metadata API

TokuKit looks books up in Open Library and adds them with their metadata; `AddBookViewModel`
drives the add screen.

- **`lookupISBN(_:)`** (ISBN-10 or 13): if the library already has the ISBN in either form, it
  returns `.owned(bookID:)` without using the network. Otherwise it returns a
  `MetadataPreview` of that exact edition (title, authors, page count, language, publishers,
  cover URL) and notes the library's copy if the edition lists another owned ISBN.
- **`searchMetadata(_:)`** by title and/or author: each result is a work's best edition for the
  user's language (`Locale.current`), with that edition's own ISBNs and language. Open it with
  `lookupEdition(key:)` for the full preview.
- **`addBook(_ NewBook)`** saves a preview's `newBook` (edit it and list the changed fields in
  `userEdited`) or a manual entry, offline, in one atomic write: authors in order, every ISBN in
  both forms, the initial status (Reading also opens a reading), and where each field came
  from. If the library already has one of the ISBNs, nothing is written and that book is
  returned (`created == false`). Publishers are shown but not stored yet; the Open Library keys
  are kept in the provenance until #215.

Lookups are `async`: the request runs on its own queue and holds neither the library nor the
main thread, and a result arriving after the library is closed (locked) is discarded
(`TokuError.closed`). Cancel through a `TokuOperation` or by cancelling the task. Errors:
`.invalid` (not an ISBN), `.notFound`, `.network` (offline), `.provider` (throttled, server
error, or unreadable data), and `.timeout` (30 s). Requests go to Open Library only, one at a
time and about one per second; nothing is sent but the ISBN or search text.

## Covers (R-06)

Covers show in the library grid and list, the Mac table, the book screen, and the add preview.
They come from Open Library and are fetched only for books on screen (and for a book just
added), never in bulk. Until a cover arrives, or when there is none, the generated placeholder
is shown; failures never show a dialog.

- **Which cover**: the Open Library cover ID the book was added with, else its edition, else one
  ISBN (ISBN-13 preferred). Open Library limits ISBN-keyed cover requests (100 per 5 minutes per
  IP), so those are spaced at least 3.1 seconds apart; every cover and metadata request shares
  one budget (one request at a time, about one per second). A key moves on to the next one only
  when Open Library says it has no cover; "no cover" is asked again after 30 days.
- **Throttling and offline**: a 403 for an ISBN cover pauses ISBN covers, and a 429 or 503 pauses
  all requests, for the response's `Retry-After` or a default that doubles while it continues.
  Pauses are saved in `provider-pauses.json` next to the library, so relaunching doesn't bypass
  them. Offline, covers stay placeholders and fetching resumes when the network returns, the
  app comes back to the foreground, or the retry time passes; nothing is recorded for being
  offline.
- **Cache**: images are `<sha256>.jpg|png` in the app's caches directory (`Caches/com.kafkade.toku/covers`),
  which the system may purge; a missing file is fetched again on view. Only JPEG and PNG images up
  to 5 MB and 4096×4096 are kept, and only from `covers.openlibrary.org` and archive.org over HTTPS.
  Unused files are removed after a day. The index of what is cached is device-local: it isn't
  synced or backed up, and sync no longer carries `cover_hash`. Another device fetches covers by
  the book's identifiers, once ISBNs sync (#286) and the edition key is a synced identifier.
- Images are decoded off the main thread as thumbnails at the size shown, and covers are
  only fetched for what is on screen, to keep large grids scrolling smoothly (checked by hand
  with a 1,000-book library; frame timing on a device is still to be measured). Debug builds' UI tests answer cover downloads from canned images
  (`TOKU_METADATA_STUB`) and can seed a 1,000-book library (`TOKU_FIXTURE=large`).

## Moving the earlier Mac library (R-14)

The earlier, unsandboxed Mac beta (`com.kafkade.toku.mac`) kept its library in
`~/Library/Application Support/dev.toku.app/library.db`, which the sandboxed app can't read
on its own. On first launch, while the app has no library (or only an empty one) and no
earlier decision, the Mac app asks:

- **Choose Earlier Library…** opens a folder picker on the old folder (choosing the folder
  grants access to `library.db` and its `-wal`/`-shm` files). The earlier app must be quit.
  `LegacyLibraryMigrator` copies the files into a private staging folder, keeps the copy
  only if no source file changed during the copy, compacts it, checks it (toku schema
  version 10 or later, integrity, row counts of every library table before and after the
  schema upgrade, foreign keys), and then installs it. The earlier folder is only read.
- **Start with an Empty Library** opens (or creates) an empty library and is remembered.
- Cancelling the picker or a failed migration keeps the choice screen so it can be retried;
  an empty library is never opened silently. *Library → Bring Library from Earlier toku
  App…* reopens the choice while the library is still empty.

Whatever sat at the destination (an empty library, or leftover `-wal`/`-shm` files) is kept
in `pre-migration-<date>/` next to `library.db`. A journal
(`.legacy-migration-pending.json`) lets the next launch, or **Try Again** on the error
screen, finish or undo an interrupted migration; the moved library is committed
(`legacy-migration.json`) before it is shown. One lock (`.legacy-migration.lock`) keeps
windows and app instances from migrating, recovering, or starting empty at the same time.
The earlier app's relay-sync settings are not migrated (the relay is dormant), and it had no
cover cache.

iPhone: no signed beta existed (OD-2), so a fresh install starts empty. On both platforms,
once a library has been created (`.library-initialized`), a missing `library.db` is
reported instead of silently recreated; starting a new empty library is an explicit choice.

## Tests

The `Toku` scheme runs the app unit tests, the launch UI test, and TokuKit's tests
(FFI ownership and concurrency, import flow, encrypted library through the
XCFramework):

```bash
# iOS Simulator
xcodebuild -project Toku.xcodeproj -scheme Toku \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro' test CODE_SIGNING_ALLOWED=NO

# macOS: ad-hoc signed with sandbox-only entitlements (UI tests need a signed runner)
xcodebuild -project Toku.xcodeproj -scheme Toku -destination 'platform=macOS' test \
  CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= \
  TOKU_MACOS_ENTITLEMENTS=App/Toku-macOS-AdHoc.entitlements

# TokuKit only (macOS host)
cd TokuKit && swift test
```

Performance and accessibility (N-06, N-07; results in
`docs/validations/performance-accessibility-baseline.md`):

- `AccessibilityUITests` runs Xcode's accessibility audit (Accessibility Inspector's checks:
  labels, contrast, hit regions, clipped text, Dynamic Type) on the main screens, on both
  platforms. On iPhone it also audits at the largest accessibility text size. CI runs the audits
  nightly and by hand, never to decide on a pull request
  ([how](../docs/ci-ui-tests.md#accessibility-audits)).
  On the iPhone simulator the audit's Dynamic Type verdict varies from run to run with no code
  change (#334). There, a Dynamic Type report is dropped only when a second Dynamic Type audit
  of the same screen doesn't repeat it and its element is certainly the same one (the only
  element with that identifier, with the same type, label, and frame); the dropped report is
  attached to the result and shown as a CI warning. Reports whose element has no identifier,
  or can't be matched that way, still fail, as does every other kind of report (past the
  documented allowances), on the Mac too. Only the audit's own timeout (domain
  `com.apple.xcode.xctest.accessibilityAudit`, code -56) is retried, up to three attempts.
- The app marks its work with signposts (subsystem `com.kafkade.toku`, category
  `performance`): Library Query (the query), Library Results (until the first row of the new
  result appears), Library Write (a library edit until the refreshed rows), Book Detail, Book
  Action (a reading action until that book's refreshed detail), Stats, Reading Now, and Library
  Page (each next page).
  `PerformanceUITests` measures Library Results and Query (status filter, sort, search), Book
  Detail, Book Action (logging progress), and Stats on the performance library, 5,000 books
  and 50,000 progress entries (`TOKU_FIXTURE=perf`). Search's 25 ms typing pause comes before
  its query and isn't included. During each measured action the test doesn't query the app
  (on the Mac every accessibility query snapshots the table on the app's main thread and would
  slow what is being measured); it checks the result afterwards. The tests are skipped unless
  you ask for them:

  ```bash
  xcodebuild … test -only-testing:TokuUITests/PerformanceUITests TEST_RUNNER_TOKU_PERF=1
  ```

- TokuKit's `PerformanceTests` time the same calls without the UI (FFI and decoding); with
  `TOKU_PERF=1` they also assert the 100 ms budget. The Rust core's baseline is
  `cargo test -p toku-ffi --release --lib perf -- --ignored --nocapture`.
- In Instruments, the os_signpost instrument shows the same intervals while you use the app.

CI (`.github/workflows/validate.yml`, jobs *Apple app (macOS)* and *Apple app (iOS)*) runs the
same commands on `macos-26`, the two in parallel. Each runs only when its platform's code
(`App/macOS` or `App/iOS`, and their entitlements) or something both share (`App/Shared`,
TokuKit, the tests, `project.yml`, the Rust core) changed. Pull requests run only some of the UI
tests, and merges to `main` run neither job: see [`docs/ci-ui-tests.md`](../docs/ci-ui-tests.md).
When GitHub's macOS runners are short of capacity, these jobs can run on a self-hosted Mac
instead: see [`docs/ci-self-hosted-mac.md`](../docs/ci-self-hosted-mac.md).

The library, add-book, and cover UI tests start each case from the same state
(`TokuUITestCase.makeApp`): a new throwaway library, Open Library answered in-process
(`TOKU_METADATA_STUB`, `offline` by default, so these tests don't touch the network), and the
iPhone library pinned to the grid with the launch arguments `-library.layout grid` (they
override the saved layout without changing it; the two tests that switch layouts opt out and
start from whichever layout is saved). The shared helpers wait for the state an action
produces: a segment is chosen with one tap and must then be selected with its screen showing,
navigation decides from what is on screen before each tap, and a library wait that times out
reports what the library shows instead (launch error, loading, failed query, empty, other
count).

Pitfalls these tests already work around; keep to them in new tests:

- **Touch Bar on CI (Mac).** Hosted macOS runners have a Touch Bar that mirrors a dialog's
  buttons, and XCUITest can't click the copies. Query dialog buttons under `app.windows`, not
  `app.buttons["Title"]`; a local Mac without a Touch Bar won't show the failure.
- **Confirmation dialogs on iOS 26** appear as a popover holding only the destructive button.
  To cancel, tap `app.otherElements["PopoverDismissRegion"]`, not a screen coordinate.
- **The Mac tests share your desktop.** Another app in front can take clicks or keyboard focus
  (`app.activate()` before clicking into a sheet helps); leave the desktop idle while they run.
- **A Mac sheet's button bar floats over the end of its form.** Scroll a row well clear of it
  before clicking, and put destructive sheet actions in a `.destructiveAction` toolbar item
  rather than at the bottom of the form.
- **Don't insert views above a field being edited.** A `Section` that appears conditionally
  above a text field rebuilds the form's rows and drops keyboard focus; show such messages in a
  `safeAreaInset` banner instead (as the edit sheet does).

## Signing

| File | Platform | Entitlements |
|---|---|---|
| `App/Toku-iOS.entitlements` | iOS | iCloud (CloudKit container `iCloud.com.kafkade.toku`), Keychain group `$(AppIdentifierPrefix)com.kafkade.toku` |
| `App/Toku-macOS.entitlements` | macOS | App Sandbox, network client, user-selected files (read/write), iCloud, Keychain group |
| `App/Toku-macOS-AdHoc.entitlements` | macOS | Sandbox, network, files only — for ad-hoc signed builds without a team |

Signed builds need the App ID `com.kafkade.toku`, the iCloud container, and the
Keychain group registered to your team (#261): set `DEVELOPMENT_TEAM` in
`project.yml` (or pick the team in Xcode). Unsigned simulator builds
(`CODE_SIGNING_ALLOWED=NO`) ignore entitlements. TestFlight delivery
(`.github/workflows/testflight.yml`) is reworked in #280.

### Sync enrollment services (#273)

Sync enrollment (`TokuKit/Sources/TokuKit/Sync/`) reaches Apple's services only through three
protocols: `SyncKeyStore` (the sync key in iCloud Keychain), `ICloudAccountObserver` (the
iCloud account and its changes), and `RemoteLibraryDirectory` (the library marker in
CloudKit). `EnrollmentDriver` runs the core's enrollment state machine through them.

- `KeychainSyncKeyStore`, the iCloud Keychain implementation, compiles everywhere but only
  works in signed builds with the Keychain group above; unsigned and ad-hoc builds never use
  it. The CloudKit implementations of the other two arrive with #275.
- TokuKit's tests (`EnrollmentDriverTests`, `RecoveryKitViewModelTests`) use in-memory fakes
  (`EnrollmentFakes.swift`), so `swift test` needs no Apple Developer Program membership,
  iCloud account, or network. Real iCloud Keychain delivery and signing in and out are
  checked on devices (#297).
- The CloudKit environment comes from `TOKU_CLOUDKIT_ENVIRONMENT` in `project.yml`
  (`development` for Debug, `production` for Release), written to the Info.plist key
  `TokuCloudKitEnvironment`. The key and the enrollment are bound to that environment.

## Goodreads import

The app uses `GoodreadsImportView` (TokuKitUI) driven by `ImportViewModel` (TokuKit):

1. **Choose** a CSV (file picker, or drop it on the Mac window). The file is copied
   into a private staging folder right away, with a coordinated read (iCloud Drive
   files download first), so no sandbox access has to outlive the picker.
2. **Preview** — a full import that is rolled back, so the counts, warnings (values that
   can't be read, such as a malformed date), and unimportable rows match exactly what the
   import will do.
3. **Import** — commits the same work. Every column is kept (#293): Date Read becomes a
   finished reading on that day with no start date, Date Added becomes the book's date added,
   and the publisher, read count, review (as plain text), and private notes are stored; the
   Spoiler flag isn't. Books already in the library are recognized by Goodreads `Book Id`, or
   by ISBN for a book added by scan, ISBN, search, or hand (such a book gets the row's
   Goodreads id so later imports recognize it by id). They only gain what they're missing —
   a read on a day they have none, an empty publisher, a review or note they never had — and
   nothing they have is changed, including what the reader edited or deleted; the preview
   counts them as "getting missing details". Importing the same file again changes nothing.
   A file whose only change is recording Goodreads ids can still be imported ("Finish
   Import"). A row whose ISBNs point to two different books can't be imported (listed with
   the reason).

Preview and import show progress and can be cancelled; a cancelled import writes
nothing. App state (not the view) refreshes the library once after an import.

The UI tests (`ImportUITests`) import the importer's fixture on iPhone and Mac. In Debug
builds with a throwaway `toku-uitest-*` library, `TOKU_IMPORT_CSV` (a fixture-sized CSV,
base64, up to 256 KB) replaces only the system file picker; Release builds don't contain it. Picking a real
export through Files (iPhone) or the open panel (sandboxed Mac) is checked by hand.

## Backup, restore, and export (R-12)

**Backup & Export** (More on iPhone, the sidebar on Mac; `BackupView` in TokuKitUI, driven by
`BackupViewModel`) works offline:

- **Back up**: a passphrase-encrypted copy of the whole library (the canonical backup of
  ADR-012, sealed per ADR-016 D7; no covers or other binaries) is written to a private
  temporary file, then saved with the system's save panel (Files on iPhone, Finder on Mac) or
  shared. The Argon2id key derivation runs without the library handle.
- **Restore**: the chosen file is copied privately, inspected, decrypted, restored into
  `library.db.restore-staged`, and verified while the library stays open. After the user
  confirms, `AppState.installRestore` closes the library, swaps the files under a journal
  (`toku_restore_install`), reopens, and commits. At launch, `toku_restore_recover` finishes
  or undoes an interrupted restore before anything opens the library. A restore turns sync
  off (see `docs/recovery.md`). Restoring is refused while an import, an add, or a backup is
  running.
- **Export**: JSON or CSV (`toku_export_library`), saved or shared.

The UI test (`BackupUITests`) backs up the demo library, changes it, and restores it with a
wrong and then the right passphrase. In Debug builds with a throwaway `toku-uitest-*`
library, saving and choosing files use a folder in the test library instead of the system's
save panel and picker; those are checked by hand.

## Dormant: watchOS

`TokuWatch/`, `TokuWatchComplication/`, and `TokuWatchShared/` are kept for later but
are not part of the project or CI: the XCFramework has no watchOS slices and TokuKit
no longer declares watchOS. Reviving them means adding watchOS slices to
`build-xcframework.sh`, the platform to `TokuKit/Package.swift`, and targets to
`project.yml`. The `group.com.kafkade.toku` App Group they used is legacy.

## Known limitations

- Adding a book by ISBN (barcode scanner) records only the ISBN until metadata lookup
  lands (#265, #270).

### What cannot be validated on Windows

- Swift compilation and Xcode project setup
- Linking against the XCFramework (any platform)
- SwiftUI rendering and interaction
- macOS-specific APIs (NSOpenPanel, drag-and-drop)
- iOS-specific APIs (AVFoundation barcode scanning, UIDocumentPicker)
- iOS simulator and device testing

All Rust FFI code is validated by the `toku-ffi` test suite which runs on all
platforms in CI.
