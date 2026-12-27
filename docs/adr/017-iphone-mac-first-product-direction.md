# ADR-017: iPhone + Mac First Product Direction (Alpha Re-baseline)

**Status**: Accepted
**Date**: 2026-11-30
**Amends**: ADR-003 (CLI design: CLI is no longer the primary interface), ADR-009 (native app
architecture: one multiplatform target, CloudKit transport), ADR-010 / ADR-013 (sync transport and
key custody for the Apple apps), ADR-016 (at-rest key source on Apple)
**Amended by**: [ADR-020](020-shared-vault-format.md) (2026-12-26): D-06 and D-07 follow the shared
kafkade vault format

> Product-level decision record for the alpha re-baseline. Scope details and acceptance criteria
> live in [release-alpha.md](../release-alpha.md). Modeled on the sibling project's re-baseline
> (kafkade/brega ADR-021).

## Amendment — 2026-12-26: Shared vault format (ADR-020)

> Approved by the maintainer on 2026-12-26. Where D-06 and D-07 differ, ADR-020 wins. toku
> adopts the shared [vault format](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md)
> with the Standard key policy, in kafkade-core's Phase 1 (storage and keys) and Phase 3 (sync).
>
> - **Kept:** opt-in sync through the user's CloudKit private database, and a missing key never
>   means "new library" (D-05); two keys with separate lives, and a random, device-only database
>   key never derived from the sync key (D-06); SQLCipher on CommonCrypto, without the system
>   `libsqlite3` (D-07). Asking for Face ID stays toku's choice.
> - **Changed (D-07):** encryption at rest is always on, with no way to turn it off and no
>   fallback to an unencrypted library
>   ([kafkade-core design](https://github.com/kafkade/kafkade-core/blob/main/docs/design.md#encryption-is-always-on)).
> - **Changed (D-06):** the sync key isn't put in iCloud Keychain by default. A second device
>   scans or types the recovery code, or scans a
>   [device QR code](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#device-qr-code)
>   from a device already set up. iCloud Keychain is a choice the person turns on (D9, D10 of the
>   [vault format](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#decisions)).
>   The recovery kit becomes the shared 30-character
>   [recovery code](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#the-code)
>   with a typo check (D2).
> - **Consequences:** iCloud Keychain is part of the trust chain for sync only when the person
>   turns it on.

## Context

Toku shipped as a CLI-first product: the CLI is "production", the web dashboard and sync relay are
production, and the SwiftUI macOS and iOS apps are labeled beta. The 1.0 epic (#186) targets CLI +
web. The owner now wants to use toku day to day on an iPhone and a Mac, and wants an alpha that is
usable on those devices sooner than the CLI + web plan allows.

An assessment of `toku-apple/` and `toku-ffi` (2026-11-30) found:

- The macOS and iOS apps build (CI job *Apple build (iOS + macOS + watchOS)*) and are wired to the
  real database through `TokuKit` for browse, search, detail, status, rating, progress, stats, and
  Goodreads import.
- **Neither app can add a book.** `toku_add_book` takes only title + author, the apps expose no add
  flow, and iOS barcode scanning stops at a TODO before metadata lookup. There is no metadata edit,
  no cover images (placeholders only), and the macOS Goodreads import cannot commit after a dry run.
- iOS has no sync UI; macOS sync speaks only to the self-hosted HTTP relay. `toku-sync-client` is
  hard-wired to that relay (SRP accounts, HTTP `SyncClient`).
- The macOS and iOS apps are separate targets with duplicated views, separate bundle IDs, separate
  data paths, no signing team, no Swift tests, and no App Sandbox / iCloud entitlements.
- Incremental sync covers Book, Session, Progress, and Tag only (#208), and merge is
  order-dependent: updates to a missing book are skipped, session updates and progress deletes are
  not merged, and tag membership ignores HLC (`crates/toku-db/src/merge.rs`). The relay wire
  encrypts fields, not whole ops.
- SQLCipher support exists behind the `sqlcipher` feature but is kept out of the Apple cross-compile,
  and the database key is a process-wide `OnceLock` that cannot be relocked.
- The beta apps store libraries under `dev.toku.app` / `dev.toku.ios` in unsandboxed or
  differently identified containers.

## Decision

| ID | Decision |
| --- | --- |
| D-01 | Primary platforms are **iPhone and macOS**. The CLI is no longer the primary interface and is kept only as an unreleased developer tool (D-10); the web dashboard, OPDS, the Windows desktop app, the self-hosted sync relay, ebook file management, and the watchOS app become **dormant** (D-10). |
| D-02 | **Rust stays the core.** The apps stay SwiftUI over the existing cbindgen C FFI (`toku-ffi`) and `TokuKit` (ADR-009); domain rules, metadata lookup, import, export, crypto, and sync reconciliation stay in Rust. Migrating to UniFFI is not part of the alpha. |
| D-03 | **One multiplatform SwiftUI app target** for iPhone and Mac with one bundle ID, **`com.kafkade.toku`**, and shared views, replacing the separate `TokuMac` / `TokuiOS` targets. Platform differences (entitlements, Info.plist, background behavior, resource use) are set per SDK and in code; if one target fails distribution validation, separate native targets share sources and keep the same ID. The Xcode project stays generated from committed XcodeGen config. |
| D-04 | Alpha scope is a **connected reading loop**: add (ISBN scan, search, manual), import Goodreads, browse/search, track reading, rate, edit, stats, backup. See release-alpha.md. |
| D-05 | iPhone ↔ Mac sync is **opt-in** and relays **client-encrypted ops through the user's CloudKit private database**. The relay, SRP accounts, the HTTP client, and the relay wire format are not used by the apps. Rust gains a new transport adapter (outbox / inbox of opaque records) with a versioned, authenticated **whole-op envelope**; only opaque routing identifiers sit outside it. The CloudKit transport lives in Swift. Enrollment is an explicit state machine: a missing Keychain item never means "new library". |
| D-06 | **Amended (ADR-020):** the sync key isn't in iCloud Keychain by default, and the recovery kit becomes the shared recovery code; see the amendment below. Two keys with separate lifecycles. The **sync key** is random, generated on sync opt-in, stored in **iCloud Keychain** (synchronizable), and backed up by a versioned **recovery kit** (shown once, verified against the library before adoption). The **database key** (when at-rest encryption is on) is random, **device-local**, and access-controlled; it is never derived from the sync key, so the biometric gate is a real key boundary. Password + Secret Key (ADR-013) is not used in the alpha and can wrap the sync key later. |
| D-07 | **Amended (ADR-020):** encryption at rest is always on; see the amendment below. **At-rest encryption is opt-in** (ADR-016 stays opt-in): SQLCipher keyed by the device-local database key, opened through explicit keyed handles (not the process-wide key), unlocked with Face ID / Touch ID, closed and cleared on relock. Recovery restores the library into a newly keyed database. Plaintext libraries rely on OS data protection. On Apple, SQLCipher uses **CommonCrypto** (no OpenSSL), and the app must not link the system `libsqlite3` (validated in #285, [docs/validations/apple-xcframework-sqlcipher.md](../validations/apple-xcframework-sqlcipher.md)). |
| D-08 | **Covers are real**: fetched from Open Library on add and on view, cached content-addressed per device, with a shared request budget, backoff, and a contact-bearing User-Agent; no bulk crawling. Sync carries provider / edition identifiers, not device-local cache hashes. Custom (user-supplied) cover art is deferred. |
| D-09 | Platform floor **iOS 26 / macOS 26**. Personal distribution first (development + TestFlight internal builds); public App Store later. The owner joins the Apple Developer Program. |
| D-10 | Out-of-scope code stays **dormant** in the repository: out of default builds, release artifacts, and gating CI; labeled; revived or removed later. The CLI is the exception: it keeps building as an unreleased developer tool in a non-gating CI job (release-alpha.md OD-1). |
| D-11 | Conflicts resolve by HLC last-writer-wins per field. Merge must be order-independent before sync ships: transactional apply with dedup, durable deferral of ops whose parent is missing, tombstones, HLC-ordered membership changes, and losing book-field values recorded for the conflict review UI (or the loss documented). |
| D-12 | Incremental sync must cover every relationship the alpha writes: author links and roles, normalized ISBNs, shelves and shelf memberships, sessions (including updates), and progress (including deletes). Work and relay compatibility are not alpha gates. |
| D-13 | The alpha ships in two measurable stages: **M1 local dogfood** (one device, offline, with backup/restore and beta-library continuity) and **M2 sync** (seed + bidirectional encrypted sync), followed by the 14-day gate on the distribution candidate. |
| D-14 | The Mac beta library (`~/Library/Application Support/dev.toku.app/`) must be migrated into the sandboxed app container; migration failure leaves the source untouched and never silently opens an empty library. No signed iPhone beta exists, so iOS has nothing to migrate. |

## Consequences

**Positive:**

- The alpha targets the owner's actual devices and daily reading loop.
- Existing Rust domain, import, export, and crypto work is reused; Swift holds only UI and platform
  glue.
- No server to run; sync stays end-to-end encrypted.
- One app target removes duplicated macOS / iOS views.

**Negative:**

- Apple ID / iCloud Keychain security becomes part of the trust chain for sync (not for local
  use, which needs neither Apple ID nor network).
- The CLI, web dashboard, relay, and Windows app stop advancing; "CLI-first" is no longer a
  non-negotiable constraint.
- CloudKit is eventually consistent and quota-limited; it adds Apple lock-in for sync transport
  (mitigated by local-first storage and open export formats).
- SQLCipher on iOS needs a working cross-compile (OpenSSL or CommonCrypto backend).

**Neutral:**

- Dormant code can be revived on the same core; the relay remains a valid future transport.
- ADR-010 / ADR-013 account and Secret Key models remain valid for a future non-Apple sync path.
