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
| `App/Shared/` | App entry point, `AppState`, book detail, progress sheet — both platforms |
| `App/iOS/` | iPhone/iPad navigation (tabs, split view), search, barcode scanner, stats glance |
| `App/macOS/` | Mac sidebar, library table and grid, stats dashboard, menu commands |
| `App/*.entitlements` | Per-platform entitlements (see [Signing](#signing)) |
| `TokuKit/` | Swift package: `TokuKit` (FFI wrapper, models, view models), `TokuKitUI` (shared views) |
| `Tests/TokuTests/` | App unit tests (library location, `AppState`) |
| `Tests/TokuUITests/` | Launch smoke test |
| `build-xcframework.sh` | Builds `build/TokuFFI.xcframework` (git-ignored) |
| `TokuWatch*/` | **Dormant** watchOS app sources; not in the project or CI (see below) |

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
directory) to use another library; the UI test uses it. Moving the library from the
earlier Mac beta (`~/Library/Application Support/dev.toku.app/`) is #283.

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

CI (`.github/workflows/validate.yml`, job *Apple app (iOS + macOS)*) runs the same
commands on `macos-26`.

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

## Goodreads import

The app uses `GoodreadsImportView` (TokuKitUI) driven by `ImportViewModel` (TokuKit):

1. **Choose** a CSV (file picker, or drop it on the Mac window). The file is copied
   into a private staging folder right away, with a coordinated read (iCloud Drive
   files download first), so no sandbox access has to outlive the picker.
2. **Preview** — a full import that is rolled back, so the counts, warnings (data
   that isn't imported yet, such as read dates), and unimportable rows match exactly
   what the import will do.
3. **Import** — commits the same work. Books already in the library (same Goodreads
   `Book Id`) are skipped untouched, so re-importing never overwrites edits.

Preview and import show progress and can be cancelled; a cancelled import writes
nothing. App state (not the view) refreshes the library once after an import.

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
