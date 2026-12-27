# Alpha release scope — source of truth

**Status:** Approved 2026-11-30 (owner). Product direction: [ADR-017](adr/017-iphone-mac-first-product-direction.md).
GitHub milestone: *Alpha — toku iPhone + Mac (personal)*; tracking epic #282.

## Which document governs

| Question | Governing document |
| --- | --- |
| What is in or out of the alpha, and how readiness is judged | **This file** |
| Why consequential decisions were made | [ADRs](adr/); the alpha product direction is [ADR-017](adr/017-iphone-mac-first-product-direction.md) |
| Long-term product vision and history | [ROADMAP.md](../ROADMAP.md) — where it disagrees with this file on scope or platform priority, **this file wins** |

This file supersedes the "1.0 = CLI + web production, native apps beta" scope in #186 for planning
purposes. Requirement IDs below are stable; issues and tests reference them.

## Target user and problem

- **User:** the owner first — a reader with an iPhone and a Mac, a multi-year Goodreads history,
  and a preference for private, owned data.
- **Problem:** reading happens away from the terminal. Adding a book in a bookstore, logging pages
  in bed, and reviewing the year on the Mac need to be native, quick, and in sync — without a
  social network or a server to run.
- **Core value:** one private, local-first app on both devices where a scanned ISBN becomes a book
  with a cover, progress is a two-tap action, and the full library and its history stay owned and
  exportable.

## Essential journeys

| ID | Journey | Boundary |
| --- | --- | --- |
| J1 | A fresh install, and every normal relaunch, opens a local library with no prompts. The library is always encrypted (ADR-020); optionally lock it with Face ID / Touch ID. | No account, Apple ID, email, server, or network required. |
| J2 | Import a Goodreads CSV with a preview, then commit. | Goodreads only; idempotent re-import. |
| J3 | Add a book by scanning an ISBN (iPhone), typing an ISBN or searching a title (both), or entering it manually. | Open Library; manual entry works offline. |
| J4 | Browse and search the library; filter by status, tag, or shelf; open a book with its cover. | Grid and list views. |
| J5 | Start, log progress on, finish, put on hold, or abandon a book; rate it and add a note. | Pages, percent, or audiobook minutes. |
| J6 | Correct a book's metadata and its tags / shelves. | User edits always win over imported or fetched values. |
| J7 | See reading statistics for this year and all time. | Existing stats engine. |
| J8 | Back up to Files (encrypted), export open formats, and restore from a backup. | Offline; needs neither Apple ID nor network. |
| J9 | Opt in to sync: edits on the iPhone appear on the Mac and back, including offline edits on both. | Same Apple ID, CloudKit private database, ciphertext only; one populated device seeds a fresh second device. |
| J10 | Recover sync on a fresh device with the recovery code or a QR code from a device already set up, or from iCloud Keychain if the user turned that on (ADR-020). | No server-side recovery. |

## Stages

| Stage | Exit criteria |
| --- | --- |
| **M1 — local dogfood** | Signed build on both devices; import with preview (R-03); manual and ISBN add (R-04, R-05); browse with on-demand covers (R-06, R-07); log and finish reading (R-08); relaunch offline; offline backup and restore (R-12). |
| **M2 — sync** | One-way seed then bidirectional encrypted foreground sync proven on fixtures and on the owner's devices (R-11, R-13, N-01); recovery on a fresh device (R-15). |
| **Gate** | The 14-day dogfood runs on the TestFlight distribution candidate (see "Release is ready when"). |

## Requirements

### Functional

| ID | Requirement | Acceptance criteria |
| --- | --- | --- |
| R-01 | Local library (J1) | Fresh install opens a working local library without iCloud, Keychain, or network; relaunch opens it without prompts unless the user turned on the Face ID / Touch ID lock. |
| R-02 | Encryption at rest, always on (J1) | Amended 2026-12-26 by ADR-020. The library is always SQLCipher keyed by a random device-only key in a Keychain item, opened by kafkade-core's shared safe-opening rules; there is no setting to turn it off and no fallback to an unencrypted library; a missing key or a failed key check never creates, resets or replaces a library; an optional Face ID / Touch ID lock (passcode fallback) closes the database and clears keys on relock. |
| R-03 | Goodreads import (J2) | Pick a CSV, preview counts and warnings, commit on both iPhone and Mac in signed sandboxed builds; re-importing the same file creates no duplicates and never overwrites user edits (including removed tags). |
| R-04 | Add by ISBN (J3) | Scanning (iPhone) or typing an ISBN-10/13 shows an edition-specific preview (title, authors, page count, language, cover) before adding; exactly that edition is stored with identifiers and provenance; an already-owned ISBN opens the existing book. |
| R-05 | Add by search and manually (J3) | Title/author search returns selectable editions; manual entry (title required; authors, pages, format, ISBN optional) works offline. |
| R-06 | Covers (J3, J4) | Covers are fetched on add and on view (no bulk crawl), cached content-addressed, shown in grid, list, and detail; throttling is distinguished from "no cover" and backed off; missing covers fall back to a generated placeholder; no network means no error dialogs. |
| R-07 | Browse and search (J4) | Grid and list views; full-text search across title and author; filters by status, tag, and shelf through a paged, filtered query; data survives relaunch. |
| R-08 | Reading tracking (J5) | Status transitions follow the core state machine; starting sets a start date and finishing sets a finish date; progress logs by page, percent, or minutes; finishing records rating (half stars) and an optional note on the session; history of sessions and progress is visible on the book. |
| R-09 | Edit metadata, tags, shelves (J6) | Edit title, subtitle, authors, page count, format, publication date, language, and description; add/remove tags and shelves; edits record user provenance and are never overwritten by import or lookup. |
| R-10 | Statistics (J7) | Books and pages for the current year and all time, and books per month for the current year, match the `toku-core` statistics engine (the same numbers `toku stats` prints) for the same database. |
| R-11 | CloudKit sync (J9) | Opt-in; changes appear on the other device during foreground sync once both are online; offline edits on both converge regardless of delivery order, duplication, or retry; every relationship the alpha writes (book fields, author links, ISBNs, tags, shelves and memberships, sessions, progress) syncs incrementally; concurrent same-field edits resolve by last writer wins with the losing value recorded for review; joining a second populated library is refused without data loss. |
| R-12 | Offline backup, export, restore (J8) | Encrypted backup to Files with authenticated contents; restore is staged and verified before replacing the library; the backup is the shared kafkade backup file (age with a passphrase, ADR-020); JSON and CSV export via the share sheet only as a separate choice, after a warning that anyone with the file can read it; restore defines what happens to sync enrollment. |
| R-13 | Version safety | Ops carry a schema/envelope version; a device that receives ops it cannot apply pauses sync, keeps them pending, keeps local data intact, and tells the user to update. |
| R-14 | Library continuity (J1) | *Withdrawn 2026-12-26 (ADR-020): no real-world toku library exists, so nothing is carried over from earlier builds; a tester deletes the old build and starts fresh.* **Mac:** the existing library in `~/Library/Application Support/dev.toku.app/` is carried into the sandboxed app's container through a guided one-time migration — either granting access to the old folder (open panel) or exporting from the last unsandboxed build and restoring (R-12). A direct copy requires the old app to be closed or a consistent SQLite snapshot (not a raw copy of a live DB/WAL). Cancelling migration is distinct from a fresh install and leaves the app able to retry; failure leaves the source untouched and never opens an empty library silently. **iPhone:** no signed beta exists, so a fresh install starts empty (verified, nothing to migrate). |
| R-15 | Sync recovery (J10) | Amended 2026-12-26 by ADR-020. Enrollment distinguishes new remote library, existing remote with a verified key, existing remote awaiting the key (recovery code or device QR code), and unavailable or changed iCloud account; the sync key stays out of iCloud Keychain unless the user turns that on; a fresh device recovers with the recovery code, a device QR code, or iCloud Keychain if turned on; a wrong code is rejected; account sign-out pauses sync without deleting or re-uploading local data. |

### Non-functional

| ID | Constraint | Acceptance criteria |
| --- | --- | --- |
| N-01 | Zero-knowledge transport | CloudKit records carry only a versioned, authenticated whole-op envelope plus opaque routing identifiers; tests assert envelope authentication (tampered HLC, device, or op id is rejected) and absence of plaintext fields, including for deletes. |
| N-02 | Local-first | Every journey except metadata lookup, cover fetch, and sync works in airplane mode and without an Apple ID. |
| N-03 | Shared core | Domain logic, metadata lookup, import, export, crypto, and sync reconciliation in Rust; Swift holds UI and platform glue (Keychain, CloudKit, camera, Files). |
| N-04 | One app codebase | One multiplatform SwiftUI target for iPhone and Mac; Xcode project generated from committed XcodeGen config. |
| N-05 | CI | Rust tests for active crates, app builds for iOS Simulator and macOS, and app-level tests on every PR that touches the app, its crates, or their dependencies; the shipped SQLCipher configuration is built in CI. Pull requests run the key UI journeys; the whole UI suite runs nightly on `main` and has passed on the release commit ([when they run](ci-ui-tests.md)). |
| N-06 | Responsiveness | Library lists render and actions complete in < 100 ms on a library of 5,000 books and 50,000 progress entries on the owner's devices. |
| N-07 | Accessibility baseline | VoiceOver labels on all controls, Dynamic Type, no meaning by color alone. |
| N-08 | FFI safety | No panics escape the FFI; one owner thread/actor opens, uses, and closes each database handle; network work never borrows the database handle; cancellation and in-flight work on lock or restore are defined and tested. |
| N-09 | Distribution readiness | Privacy manifest and required-reason API declarations, export-compliance answers, the app icon from the toku brand (the new mark, [#355](https://github.com/kafkade/toku/issues/355)), and the CloudKit production schema are in place before the distribution candidate. |
| N-10 | Data ownership promise | The app shows, in About (iPhone) and Settings (Mac), that the library stays on the user's devices with no toku account or servers, that sync is opt-in and end-to-end encrypted through the user's own iCloud, that data is never sold or shared, and that lookups send only an ISBN or search text to Open Library; every statement stays true of the shipped build (no analytics, no toku-operated servers). |

Platform floor: iOS 26 / macOS 26. Distribution: development and TestFlight internal builds for
the owner.

## Explicitly not in the alpha

- CLI/TUI, web dashboard, OPDS, Windows desktop, self-hosted sync relay, SRP accounts, managed SaaS.
- watchOS app and complication, widgets, Siri / App Intents, share extension, iPad-specific layouts.
- Calibre and StoryGraph import; BibTeX and Markdown export.
- Ebook file management and format conversion.
- Works / edition grouping UI, series management UI, mood / pace / content-warning editing,
  reading goals, year-in-review visuals beyond R-10.
- Google Books fallback, bulk cover backfill, custom cover art, and syncing cover images.
- Silent push / background refresh sync (foreground and launch sync only), merging two populated
  libraries, and preserving arbitrary unknown fields across schema versions (R-13 suspends instead).
- Languages other than English.
- Public App Store release and external security review (both required before a public release,
  not for this personal alpha).

## Release is ready when

1. R-01…R-15 and N-01…N-09 pass their acceptance criteria.
2. The owner has used the TestFlight distribution candidate daily on both devices for 14 consecutive days with no data loss; a data-integrity fix restarts the clock.
3. A clean-device recovery (J10) and an offline backup restore (J8) have each succeeded at least once.
4. No open `security` issue and no open bug that loses data in the milestone.

## Existing out-of-scope code (containment)

Out-of-scope code stays in the repository **dormant**: excluded from default builds, release
artifacts, and gating CI; labeled; removed later if unused. The CLI is the one exception: it is kept
building as an unreleased **developer tool** (OD-1) but stays out of the alpha product.

| Area | Containment |
| --- | --- |
| `toku-cli` (incl. TUI) | **Developer tool** (OD-1): workspace member outside `default-members`; `publish = false`; no release artifacts; `cargo build -p toku-cli` in a non-gating CI job (it compiles `toku-web` and `toku-files` transitively without bringing them back into scope). Used only on CLI-owned scratch libraries or app backups restored into one; never pointed at the app's live library. |
| `toku-web` (incl. OPDS), `toku-desktop`, `toku-sync` (relay), `toku-files` | Remove from `default-members`; `publish = false`; a `DORMANT.md` note per crate; no release artifacts; may build in a non-gating CI job. |
| `TokuWatch`, `TokuWatchComplication`, `TokuWatchShared`; separate `Toku/` and `TokuiOS/` targets | Watch targets removed from the generated project and marked dormant; macOS / iOS sources become the single app target, then the old target folders are deleted. |
| `release.yml` (CLI binaries, crates.io), `docker.yml` (relay image) | Both triggers (tag push and manual dispatch) disabled before the alpha tag: moved to `.github/dormant-workflows/` (#263). Automated crates.io publishing of the library crates is suspended with it. |
| Core crates the app uses (`toku-core`, `toku-db`, `toku-import`, `toku-meta`, `toku-export`, `toku-sync-client`, `toku-ffi`) | Stay active. Relay-only capabilities (SRP, HTTP client) stay compiled but are not exposed through the app's FFI surface. |
| Required status check contexts | Changing a **required check context** must be coordinated with `kafkade/github-infra` (`repos/toku/main.tf`, `required_status_checks`) or PRs block. Renaming a child job while the `Validate` aggregate stays stable needs no IaC change. |

## Dependencies, assumptions, risks

- **Dependencies:** Apple Developer Program membership (CloudKit, iCloud Keychain sync, signing);
  bundle ID `com.kafkade.toku` and iCloud container `iCloud.com.kafkade.toku` registered; one App
  Store Connect record named "toku" with iOS and macOS platforms.
- **Assumptions:** one user, one Apple ID, two devices; library size up to ~5,000 books.
- **Risks:**
  - App Store name "toku" may be taken; not confirmed until reserved.
  - SQLCipher cross-compiling for iOS (vendored OpenSSL) may need a different crypto backend.
  - CloudKit is eventually consistent with quotas (ops are idempotent by id).
  - Open Library rate limits and gaps for non-English editions (#242).
  - iCloud Keychain puts Apple ID security in the sync trust chain, only if the user turns on keeping the sync key there (ADR-020).
  - Required status checks live in `kafkade/github-infra` (`repos/toku/main.tf`); keep them equal
    to the `Validate` aggregate (stale `Rust (...)` contexts removed in #263).

## Resolved decisions

- **OD-1 (2026-12-01): the CLI is an unreleased developer tool.** It keeps building in a non-gating
  CI job and is not released (no binaries, no crates.io). It works only on CLI-owned scratch
  libraries (and, once a compatible restore exists, on an app backup restored into one). The CLI
  opens `<data-dir>/toku.db` with create-and-migrate semantics, while the app uses `library.db`, so
  pointing `--data-dir` at the app's folder creates or migrates a **separate** `toku.db` rather than
  opening the app's library. Direct read-only inspection of the app's library, if
  needed, is a separate future issue (explicit path, read-only open, no migrations, query commands
  only; plaintext libraries only — the app's device-local database key is never exposed to the
  CLI).
- **OD-2 (2026-12-01): one bundle ID, `com.kafkade.toku`, for iPhone and Mac.** One App Store
  Connect record with iOS and macOS platforms gives one purchase across both. Platform differences
  (entitlements, Info.plist keys, background behavior, resource use) are set per SDK in build
  settings and per platform in code, so one ID does not limit what either app can do. If one
  multiplatform target fails distribution validation, separate native targets sharing sources keep
  the same ID. The old `com.kafkade.toku.ios` / `com.kafkade.toku.mac` IDs and the `dev.toku`
  prefix are legacy and are replaced in #262 / #280; no signed beta exists, so there is no iOS
  container to preserve.
