# Implementation Plan: Sync key, recovery kit, and enrollment

**Branch**: Not used (Spec Kit's Git extension is not installed; see `AGENTS.md`) | **Date**: 2026-12-21 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/002-sync-key-enrollment/spec.md` (accepted 2026-12-21, decisions D1 A, D2 A, D3 A, D4 B, D5 A)

**Status**: Accepted 2026-12-22. Implementation authorized 2026-12-22.

## Summary

Add the sync key, the recovery kit, and the enrollment state machine that ADR-017 D-05/D-06
require, as the first piece of M2 sync (#273). The core generates a random 256-bit key, publishes
a non-secret check value with the library, and encodes the key as a `TKS1-` kit whose two check
characters catch every typo and adjacent swap ([R1](research.md#r1-recovery-kit-code-and-checksum-d1-a),
[R3](research.md#r3-library-check-value)). Enrollment is a pure Rust state machine that returns
actions (account, remote, Keychain, kit, start/stop sync) and consumes their results as events
([R4](research.md#r4-where-the-state-machine-lives-and-how-it-talks-to-the-app)); its state is
persisted per library and bound to library id, iCloud account, and CloudKit environment. The
key crosses the FFI only as an opaque handle ([R5](research.md#r5-keeping-the-key-out-of-the-wrong-places-across-the-ffi)).
Swift adds the Keychain store, the protocols #275 implements for CloudKit, a driver that runs
actions, and the one-time kit screen. Everything is tested with simulated services; real iCloud
checks are #297.

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.92; Swift 5 language mode (TokuKit tools 5.10), SwiftUI

**Primary Dependencies**: Existing only: `aes-gcm`, `base64`, `getrandom`, `zeroize`, `sha2`, `uuid`, `serde_json` (core); `rusqlite`, `refinery` (db); cbindgen (ffi); Security framework (Keychain) in Swift. No new crates.

**Storage**: Library database migration `V27__sync_enrollment.sql` (one-row table; [data-model](data-model.md#enrollment-state)); the key in one iCloud Keychain item per (environment, library) ([R6](research.md#r6-the-keychain-item)); nothing in backups or exports.

**Testing**: `cargo test` (core unit and scenario tests, db, ffi); `swift test` in TokuKit with fakes; owner checks on devices under #297.

**Target Platform**: iOS 26 / macOS 26 apps via `toku-ffi`; Rust tests on Linux, macOS, Windows CI.

**Project Type**: Rust core library crates plus a native SwiftUI app.

**Performance Goals**: Kit decode and check-value verification are microseconds (AES-GCM on 32 bytes); SC-004's 2-minute kit entry is human time.

**Constraints**: No key, Keychain, or iCloud before opt-in (R-01, SC-002); key never outside Keychain and the kit (FR-015, SC-005); decisions in the core (N-03); no panics across the FFI (N-08); testable without the Developer Program (FR-019).

**Scale/Scope**: One user, two devices, one synced library per account. Rust: `toku-core` (crypto, kit, state machine), `toku-db` (migration, persistence), `toku-ffi` (handles, apply/state). Swift: `TokuKit/Sync` and one view in `TokuKitUI`. No CloudKit code (that's #275).

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

| Principle | Check | Result |
| --- | --- | --- |
| I. AGENTS.md governs | Local-first (nothing before opt-in; local data never deleted); no social features; data ownership (kit is the user's; no escrow); Rust core with Swift as glue; `thiserror` in libraries; no `unwrap()` in user-facing paths; refinery migration | Pass |
| II. Product truth and scope | Traces to R-15, R-01, R-11, R-13, N-01–N-03, N-08 and J9/J10; #273 is in the Alpha milestone; CloudKit, envelope, seeding, recovery screens stay in #275/#274/#277 | Pass |
| III. Approval gates | Spec accepted 2026-12-21; this plan awaits approval; implementation isn't authorized; ADR-019 stays Proposed until accepted | Pass |
| IV. Evidence over claims | Every FR and SC has a named check below; device checks marked "Blocked: #297" | Pass |
| V. Git and tracker boundaries | No Git writes, branches, or issue edits | Pass |
| VI. Specs are not releases | No user-visible change until #275 wires the screens, so no `Unreleased` entry here (the kit view isn't reachable yet); version formats (kit v1, check value v1) are new and independent of the app version | Pass |
| Spec-driven workflow | Required: touches keys, recovery, persisted data, and the FFI surface | Pass |
| CI / merge gates | No workflow changes; new tests run in existing jobs | Pass |

Post-design re-check (after Phase 1): still passes. One addition beyond the spec's wording: the
Info.plist environment value (R7) is a build setting, not a new entitlement; #280 owns the
entitlement itself.

## Project Structure

### Documentation (this feature)

```text
specs/002-sync-key-enrollment/
├── spec.md
├── plan.md              # This file
├── research.md          # Phase 0
├── data-model.md        # Phase 1
├── quickstart.md        # Phase 1
├── contracts/
│   ├── enrollment-ffi.md
│   ├── recovery-kit-format.md
│   └── app-services.md
├── checklists/requirements.md
└── tasks.md             # /speckit-tasks (not created yet)
```

### Source Code (repository root)

```text
crates/
├── toku-core/
│   ├── src/crypto.rs                    # SyncKey::generate; sync key check value (kc1)
│   ├── src/crypto/recovery_kit.rs       # TKS1 codec, GF(32) check, document (text/HTML), vectors
│   ├── src/sync_enrollment.rs           # states, events, actions, transition fn, invariants
│   └── tests/enrollment_scenarios.rs    # simulated two-device world (SC-001)
├── toku-db/
│   ├── migrations/V27__sync_enrollment.sql
│   ├── src/enrollment.rs                # load/apply in one transaction; library_has_books
│   └── tests/enrollment.rs
└── toku-ffi/
    ├── src/enrollment.rs                # TokuSyncKey handle, kit decode/render, state/apply
    ├── tests/no_secret_leaks.rs         # SC-005 scan
    └── toku.h                           # regenerated
toku-apple/
├── project.yml                          # Info.plist TokuCloudKitEnvironment per configuration
├── TokuKit/Sources/TokuKit/Sync/
│   ├── SyncKeyHandle.swift              # owns a TokuSyncKey*; frees on deinit
│   ├── AppServices.swift                # SyncKeyStore, ICloudAccountObserver, RemoteLibraryDirectory
│   ├── KeychainSyncKeyStore.swift       # real store (signed builds only)
│   └── EnrollmentDriver.swift           # runs core actions, feeds events back
├── TokuKit/Sources/TokuKit/FFI/TokuFFI+Enrollment.swift
├── TokuKit/Sources/TokuKitUI/RecoveryKitView.swift   # show once, save/print/share, confirm
└── TokuKit/Tests/TokuKitTests/Enrollment*.swift      # driver + kit view model with fakes
docs/
├── adr/019-sync-key-enrollment.md       # Accepted
└── recovery.md                          # new section: the iCloud sync recovery kit
```

**Structure Decision**: Follows the existing crate split (pure core, db persistence, FFI
wrappers) and TokuKit's `FFI` / `ViewModels` / `TokuKitUI` layout; the new `Sync` folder holds
the platform glue that #275 builds on.

## Complexity Tracking

No violations.

## Architecture decisions

- [ADR-019: Sync key enrollment — recovery kit v1, key check, and an effects-based state machine](../../docs/adr/019-sync-key-enrollment.md) (Accepted): kit code `TKS1` with a GF(32) check, `kc1` check value bound to the library id, a pure state machine that returns actions, the key as an opaque FFI handle, one Keychain item per (environment, library).

## Data, security, and recovery design *(mandatory)*

- **Migrations and compatibility**: `V27` adds `sync_enrollment` (one row; absent = off), so every existing library is unchanged and not enrolled. The relay `[sync]` config and `sync_device` are untouched. The kit (`TKS1`) and check value (`kc1`) carry versions; unknown versions are refused as "made by a newer toku", never treated as wrong keys. The table isn't part of the canonical backup (tables are listed explicitly), so restores neither carry nor clear enrollment until #287 decides.
- **Failure and interruption handling**: Each transition is one transaction. Creation stores the key before publishing the library, and an unfinished attempt resumes from a fresh remote look on `refresh` ([R8](research.md#r8-two-devices-creating-at-once-and-interruptions)). A failed or incomplete remote look never creates a library. Keychain failures leave the state unchanged with `keychain_failed`; there's no fallback key or plaintext path. Losing every copy of the key leaves each device's local library intact; only the remote copy becomes unreadable.
- **Security boundaries**: The key is generated in Rust, held behind `TokuSyncKey`, exported only into the Keychain item (synchronizable, `AfterFirstUnlock`, app access group), and rendered only into the kit shown once. JSON, errors, logs, the database, backups, and exports never contain it (scanned in tests). The check value and library id are non-secret. Keys from the Keychain or a kit are verified before use, because the Keychain may keep or merge items across sign-outs (R6). The sync key and the database key (#276) are independent.
- **Unchanged guarantees**: Local use with sync off makes no Keychain or iCloud calls (R-01). Op emission, merge, backups, exports, and the CLI behave as before. No local data is deleted by any enrollment transition.

## Verification *(mandatory)*

| Criterion | Command or procedure | Result | Evidence |
| --- | --- | --- | --- |
| FR-001 | `cargo test -p toku-core --lib sync_enrollment::tests::nothing_before_turn_on`; `swift test --filter testNoServiceCallsBeforeTurnOn` | Pass | 1 passed; Swift 1 passed, 0 failures (2026-12-22) |
| FR-002 | `cargo test -p toku-core --lib sync_enrollment` (transition tests covering the table's rows, plus `unhandled_events_leave_the_state_unchanged`) | Pass | 34 passed, 0 failed (2026-12-22) |
| FR-003 | `cargo test -p toku-core --lib sync_enrollment::tests::failed_look_never_creates` | Pass | 1 passed (2026-12-22) |
| FR-004 | `cargo test -p toku-core --lib sync_key_check` and `--lib sync_enrollment::tests::create_generates_key_identity_and_check_value` | Pass | 3 passed; 1 passed (2026-12-22) |
| FR-005 | `cargo test -p toku-core --test enrollment_scenarios simultaneous_first_enrollment` | Pass | 1 passed, both orders of arrival (2026-12-22) |
| FR-006 | `cargo test -p toku-core --lib sync_enrollment::tests::unverified_key_is_rejected` | Pass | 1 passed (2026-12-22) |
| FR-007 | `cargo test -p toku-core --lib recovery_kit` (exhaustive single errors and adjacent swaps, versions, lenient input, vectors) | Pass | 10 passed (2026-12-22) |
| FR-008 | `cargo test -p toku-ffi --lib enrollment::tests::kit_renders_only_until_confirmed`; `swift test --filter RecoveryKitViewModelTests`; on-screen flow | Pass (on-screen flow: Blocked: wired in #275) | 1 passed; Swift 4 passed (2026-12-22) |
| FR-009 | `cargo test -p toku-core --test enrollment_scenarios account_or_environment_mismatch_pauses` | Pass | 1 passed (2026-12-22) |
| FR-010 | `cargo test -p toku-core --test enrollment_scenarios sign_out_and_back_in`, `other_account_new_library` (D4 B) | Pass | 1 passed each (2026-12-22) |
| FR-011 | `cargo test -p toku-core --test enrollment_scenarios sync_off` (`sync_off_and_on`, `sync_off_before_confirming_the_kit`); `cargo test -p toku-db --test enrollment turning_off_keeps_the_last_bound_library` | Pass | 2 passed; 1 passed (2026-12-22) |
| FR-012 | `cargo test -p toku-core --test enrollment_scenarios populated_join_refused`; `cargo test -p toku-db --test enrollment library_has_books_ignores_deleted_books` | Pass | 1 passed each (2026-12-22) |
| FR-013 | `cargo test -p toku-core --test enrollment_scenarios library_missing_then_start_new` | Pass | 1 passed (2026-12-22) |
| FR-014 | `cargo test -p toku-core --test enrollment_scenarios interruption_after_each_step`; `cargo test -p toku-db --test enrollment transition_is_atomic`; `swift test --filter testLaunchForegroundAndAccountChangeRefresh` | Pass | 1 passed each; Swift 1 passed (2026-12-22) |
| FR-015 | `cargo test -p toku-ffi --lib no_secret_leaks` (a unit-test module: `toku-ffi` builds only `cdylib`/`staticlib`, so `tests/` can't link it) | Pass | 2 passed: the scan and a probe that the scan catches every form (2026-12-22) |
| FR-016 | `cargo test -p toku-core --lib crypto::tests::independent_of_db_key`; code review of `crypto.rs` (the check value uses the sync key directly, no shared derivation) | Pass | 1 passed (2026-12-22) |
| FR-017 | Code review: `EnrollmentDriver` only maps actions to services and results to events (kit decoding reports input errors and never decides); `swift test --filter EnrollmentDriverTests` | Pass | Swift 5 passed (2026-12-22) |
| FR-018 | `cargo test -p toku-core --lib sync_enrollment::tests::every_state_has_reason_and_user_actions` | Pass | 1 passed (2026-12-22) |
| FR-019 | All of the above run without signing; device checks listed under #297 | Pass (device checks: Blocked: #297) | Run locally unsigned: active-package `cargo test` 743 passed, `swift test` 101 passed (2026-12-22) |
| SC-001 | `cargo test -p toku-core --test enrollment_scenarios` (all scenarios) | Pass | 14 passed (2026-12-22) |
| SC-002 | `swift test --filter testNoServiceCallsBeforeTurnOn`; `cargo test -p toku-db --test enrollment absent_row_is_off` | Pass | Swift 1 passed; 1 passed (2026-12-22) |
| SC-003 | `cargo test -p toku-core --lib recovery_kit::tests::detects_every_single_error_and_adjacent_swap`, `--lib sync_enrollment::tests::kit_for_other_library_rejected` | Pass | 1 passed each (2026-12-22) |
| SC-004 | Device check 2 and 3 in [quickstart](quickstart.md#5-on-the-owners-devices-297-needs-the-developer-program) (no typing when the key arrives; timed kit entry) | Blocked: #297 |  |
| SC-005 | `cargo test -p toku-ffi --lib no_secret_leaks` | Pass | 2 passed (2026-12-22) |

## Revisions

<!-- Append approved changes to the plan here instead of rewriting it. -->

- **2026-12-22, during T011 (implementation authorized):** The transition table's "`off`
  (checking)" step became an explicit persisted state, `checking`, so "the reader turned sync
  on and iCloud hasn't answered yet" survives a relaunch (spec edge case "can't reach iCloud").
  `data-model.md` (state list, CHECK values, transition rows) and
  `contracts/enrollment-ffi.md` (state values) were updated to match. Also: when a transition
  creates a library, the core returns `KeyChange::GenerateNew` and the caller generates the key
  and attaches its check value (`Outcome::attach_new_key`), keeping `transition` pure.

- **2026-12-22, during T026:** `toku_recovery_kit_decode` takes a third out-parameter: on a
  refused kit it writes `{"error": "kit_typo" | "kit_newer_version" | "not_a_kit", "group"?,
  "message"}`, so the app can show the right reason (FR-018) without parsing a message.
  `toku_recovery_kit_render` verifies the key against the library before rendering.
  `contracts/enrollment-ffi.md` updated.

- **2026-12-22, during T043 and T046:** Four rows changed while implementing US4 and US5;
  `data-model.md` updated to match.
  1. `start_new_library` goes to `checking` with the binding cleared and the key discarded,
     not straight to `creating`. A new library is then created only after a completed look
     finds none (invariant 1). If the chosen account already has a library, the device joins
     it or is refused, instead of racing it.
  2. `refresh` in `enrolled`, `awaiting_key`, and `paused` starts with `check_account`. The
     account and environment are compared with the binding before anything is looked at, so
     an account change is noticed in every bound state that refreshes (FR-009).
  3. `turn_off` keeps `attempt_id`. Rejoining a library this device created but whose kit was
     never confirmed resumes the creation (`creating`, `lookup_key`) and shows the kit again
     (D2 A), instead of enrolling without a kept kit. A paused creation that hadn't been
     published resumes the same way.
  4. `join_refused` + `refresh` goes back to `checking`, so a reader who removed the books can
     join without turning sync off and on.
  The app's `EnrollmentDriver` gained `start()` (launch: observe account changes, then
  refresh) and `submitKit(_:)` with `kitProblem` (decode errors, which never reach the core).

## Approval

<!--
  Only the maintainer approves. Implementation needs its own explicit
  authorization, recorded as a separate row.
-->

| Date | Gate | Decision |
| --- | --- | --- |
| 2026-12-22 | Plan | Accepted. ADR-019 stays Proposed (not part of this approval). |
| 2026-12-22 | Implementation | Authorized (maintainer ran `/speckit-implement`). |
| 2026-12-24 | ADR-019 | Accepted. |
