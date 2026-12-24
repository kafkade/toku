---

description: "Tasks for sync key, recovery kit, and enrollment (#273)"
---

# Tasks: Sync key, recovery kit, and enrollment

**Input**: Design documents from `specs/002-sync-key-enrollment/` ([plan.md](plan.md), [spec.md](spec.md), [research.md](research.md), [data-model.md](data-model.md), [contracts/](contracts/), [quickstart.md](quickstart.md))

**Prerequisites**: Spec accepted 2026-12-21 (D1 A, D2 A, D3 A, D4 B, D5 A); plan accepted 2026-12-22; ADR-019 Proposed. Implementation needs the maintainer's separate authorization (`AGENTS.md`, Spec-Driven Workflow).

**Tests**: Included. The plan's Verification table names a test for every FR and SC; write each test before its implementation and see it fail.

**Organization**: Tasks are grouped by user story (US1 to US5 from spec.md) so each story can be implemented and tested on its own once Phase 2 is done.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: Can run in parallel (different files, no dependencies on incomplete tasks)
- **[Story]**: Which user story this task belongs to (US1 to US5)
- Paths are relative to the repository root

## Path Conventions

Rust crates in `crates/<crate>/src/` with unit tests in the same file (`#[cfg(test)] mod tests`) and integration tests in `crates/<crate>/tests/`; migrations in `crates/toku-db/migrations/`; the app in `toku-apple/` (TokuKit package: `Sources/TokuKit`, `Sources/TokuKitUI`, `Tests/TokuKitTests`). Commands are in [quickstart.md](quickstart.md). Field constraints are cited as `data-model.md` *Entity.field* and not restated.

## Phase 1: Setup (Shared Infrastructure)

**Purpose**: empty modules and the build setting every later task assumes.

- [X] T001 Add empty modules `sync_enrollment` (`crates/toku-core/src/sync_enrollment.rs`, declared in `crates/toku-core/src/lib.rs`) and `recovery_kit` (`crates/toku-core/src/crypto/recovery_kit.rs`, declared in `crates/toku-core/src/crypto.rs`); `cargo build -p toku-core` passes (verified: `cargo build -p toku-core` passed)
- [X] T002 [P] Add the Info.plist key `TokuCloudKitEnvironment` = `$(TOKU_CLOUDKIT_ENVIRONMENT)` to the app target in `toku-apple/project.yml`, with `TOKU_CLOUDKIT_ENVIRONMENT` set to `development` for Debug and `production` for Release (research R7; values per `data-model.md` *Enrollment binding.environment*); `xcodegen generate` and both app builds pass (verified: `xcodegen generate`; Debug Mac build has `TokuCloudKitEnvironment` = `development` in its Info.plist; Release resolves `TOKU_CLOUDKIT_ENVIRONMENT = production`; iOS Simulator build succeeded. Deviation: the generated Info.plist can't hold custom keys, so the key lives in a partial `toku-apple/App/Toku-Info.plist` merged via `INFOPLIST_FILE`)
- [X] T003 [P] Create the folder `toku-apple/TokuKit/Sources/TokuKit/Sync/` with an empty `AppServices.swift` so later tasks have a home; `swift build` in `toku-apple/TokuKit` passes (verified: `swift build` in `toku-apple/TokuKit` passed)

---

## Phase 2: Foundational (Blocking Prerequisites)

**Purpose**: the key, the check value, the state-machine types and persistence, the FFI plumbing, the Swift glue, and the simulated world. After this phase every event is accepted and stored, but only `turn_on` → `check_account` does anything; no story behavior exists yet.

**⚠️ CRITICAL**: No user story work can begin until this phase is complete.

### Tests (write first, see them fail)

- [X] T004 [P] Tests for `SyncKey::generate` in `crates/toku-core/src/crypto.rs`: 32 bytes per `data-model.md` *Sync key*, two keys differ, `Debug` stays redacted, RNG failure is an error not a panic (FR-004) (verified: `cargo test -p toku-core --lib crypto::tests` passed; failed first on the missing `SyncKey::generate`)
- [X] T005 [P] Tests `sync_key_check` in `crates/toku-core/src/crypto.rs` for `data-model.md` *Library check value*: verifies for its key and library; a different key or library id fails; malformed input fails without panicking; an unknown prefix (`kc2.`) is reported as newer, not as a mismatch; `independent_of_db_key` (the check value isn't the db verifier and verifying one never accepts the other) (FR-004, FR-006, FR-016) (verified: same run; includes `independent_of_db_key`; failed first on the missing check-value functions)
- [X] T006 [P] Tests in `crates/toku-core/src/sync_enrollment.rs`: events, actions, and results serialize exactly as [contracts/enrollment-ffi.md](contracts/enrollment-ffi.md); `every_state_has_reason_and_user_actions` (FR-018); unhandled event in any state leaves the state unchanged (verified: `cargo test -p toku-core --lib sync_enrollment` passed, 5 tests)
- [X] T007 [P] Tests in `crates/toku-db/tests/enrollment.rs`: `absent_row_is_off`; V27 on a populated library keeps every row and starts *off*; `transition_is_atomic` (a failure after computing the transition leaves the row unchanged); the canonical backup and the JSON/CSV exports contain no enrollment data; the CHECK constraints reject values outside `data-model.md` *Enrollment state.state*, *Enrollment state.environment*, *Enrollment state.pause_reason*, and a second row (*Enrollment state.id*) (verified: `cargo test -p toku-db --test enrollment` passed, 6 tests; failed first on the missing functions)
- [X] T008 [P] Tests in `crates/toku-ffi/src/enrollment.rs`: key handle lifecycle (`toku_sync_key_from_bytes` rejects length ≠ 32; export needs a 32-byte buffer; free accepts null); `toku_enrollment_state` and `toku_enrollment_apply` follow the JSON contract; an unknown event type returns `ErrorInvalidInput` with the state unchanged; no output or `toku_last_error` contains key bytes (verified: `cargo test -p toku-ffi --lib enrollment` passed, 4 tests)
- [X] T009 [P] Tests `EnrollmentDriverTests` in `toku-apple/TokuKit/Tests/TokuKitTests/EnrollmentDriverTests.swift`: `testNoServiceCallsBeforeTurnOn` (fakes record zero calls across init and refresh while *off*; SC-002); actions run in order and each result is reported as the matching event (verified: `swift test --filter Enrollment` passed, 2 tests)

### Implementation

- [X] T010 Implement `SyncKey::generate` and the check value (`make_sync_key_check`, `verify_sync_key_check` → `Verified | Mismatch | NewerVersion`) in `crates/toku-core/src/crypto.rs`, following `data-model.md` *Sync key* and *Library check value* and research R2/R3 (depends on T004, T005) (verified: T004/T005 tests pass; `KeyCheck` is `Verified | Mismatch | NewerVersion`)
- [X] T011 Implement the state-machine types in `crates/toku-core/src/sync_enrollment.rs`: `State` (values per `data-model.md` *Enrollment state.state*), `PauseReason` (*Enrollment state.pause_reason*), `Environment` (*Enrollment binding.environment*), `Binding`, `Event`, `Action`, `Reason`, `UserAction`, `Context { library_has_books, last_bound_library }`, and `transition(state, event, ctx) -> Outcome` that handles only `turn_on` (→ `check_account`) and leaves every other event unchanged with a reason; serde shapes per the FFI contract (depends on T006) (verified: T006 tests pass. Revision recorded in plan.md: explicit `checking` state; `KeyChange` reports key changes so `transition` stays pure)
- [X] T012 Add `crates/toku-db/migrations/V27__sync_enrollment.sql` creating the one-row table with the columns and constraints of `data-model.md` *Enrollment state* (*.id*, *.state*, *.library_id*, *.account_id*, *.environment*, *.check_value*, *.attempt_id*, *.kit_confirmed_at*, *.pause_reason*, *.observed_account_id*, *.updated_at*) (verified: T007 constraint test passes; full `cargo test -p toku-db` passed, 272 tests)
- [X] T013 Implement `crates/toku-db/src/enrollment.rs` (exported from `crates/toku-db/src/lib.rs`): `load_enrollment` (absent row = *off*) and `apply_enrollment_event` that, in one transaction, loads the row, builds `Context` (`library_has_books` = any non-deleted book; `last_bound_library` from the row), calls `transition`, and saves the result (depends on T007, T011, T012) (verified: T007 tests pass, including `transition_is_atomic`; ids from `random_id` (v4 via `getrandom`) because the workspace `uuid` has only v7)
- [X] T014 Implement `crates/toku-ffi/src/enrollment.rs` (module in `crates/toku-ffi/src/lib.rs`): `TokuSyncKey` (zeroized on free), `toku_sync_key_generate`, `toku_sync_key_from_bytes`, `toku_sync_key_export`, `toku_sync_key_free`, `toku_enrollment_state`, `toku_enrollment_apply`, `toku_enrollment_key` per [contracts/enrollment-ffi.md](contracts/enrollment-ffi.md); keep the core's current key for a database handle in FFI memory only; wrap every entry point in `ffi_guard`; regenerate `crates/toku-ffi/toku.h` (depends on T008, T013) (verified: T008 tests pass; `toku.h` regenerated; clippy clean. The held key is dropped in `toku_close`. Contract status name corrected to `ErrorInvalidArgument`)
- [X] T015 [P] Swift wrapper: `toku-apple/TokuKit/Sources/TokuKit/Sync/SyncKeyHandle.swift` (owns a `TokuSyncKey*`, frees in `deinit`, exports only into a caller buffer that it overwrites after use) and `toku-apple/TokuKit/Sources/TokuKit/FFI/TokuFFI+Enrollment.swift` (state, apply, key, render, decode with typed results) (depends on T014) (verified: `swift test --filter Enrollment` builds and passes after rebuilding the xcframework)
- [X] T016 [P] Swift protocols in `toku-apple/TokuKit/Sources/TokuKit/Sync/AppServices.swift` per [contracts/app-services.md](contracts/app-services.md) (`SyncKeyStore`, `ICloudAccountObserver`, `RemoteLibraryDirectory`, `CloudEnvironment` read from `TokuCloudKitEnvironment`), and fakes in `toku-apple/TokuKit/Tests/TokuKitTests/EnrollmentFakes.swift` (Keychain with controllable delivery, account with switchable status, remote with atomic create-if-absent and failure injection) (verified: fakes used by the passing driver tests)
- [X] T017 Implement `toku-apple/TokuKit/Sources/TokuKit/Sync/EnrollmentDriver.swift`: runs the actions returned by apply through the protocols, reports each result as the matching event, exposes the current state for the UI, and makes no decision of its own (FR-017) (depends on T009, T015, T016) (verified: T009 tests pass)
- [X] T018 Build the simulated world in `crates/toku-core/tests/enrollment_scenarios.rs`: devices with their own enrollment state, books, and pending changes; one shared remote with atomic create-if-absent and injectable failures; a Keychain per account with per-device delivery delays; account switching; and the assertion helper "exactly one remote library, no book or pending change lost or duplicated" (SC-001) (depends on T011) (verified: `cargo test -p toku-core --test enrollment_scenarios` passed (smoke scenario); checkpoint: `cargo test -p toku-core -p toku-db -p toku-ffi` 543 passed, clippy and fmt clean)

**Checkpoint**: `cargo test -p toku-core -p toku-db -p toku-ffi` and `swift test --filter Enrollment` pass; enrollment is stored, but only *off* → checking works.

---

## Phase 3: User Story 1 - Turn on sync on the first device and keep a recovery kit (Priority: P1) 🎯 MVP

**Goal**: An empty account gets one new library with its key in iCloud Keychain, a published check value, and a kit shown once until confirmed.

**Independent Test**: In the simulated world, one device turns on sync against an empty remote and ends *enrolled* in the only library; its kit decodes to the stored key and verifies; nothing happens before `turn_on` (spec US1).

### Tests for User Story 1

- [X] T019 [P] [US1] Tests `recovery_kit` in `crates/toku-core/src/crypto/recovery_kit.rs` for `data-model.md` *Recovery kit.code* and [contracts/recovery-kit-format.md](contracts/recovery-kit-format.md): round trip; fixed test vectors; `detects_every_single_error_and_adjacent_swap` (for at least 1,000 random keys, every position including the check characters, every other symbol, and every adjacent swap of unequal characters); lenient input (case, spaces, dashes, `0`/`1`/`8`); non-zero tail bits rejected; version `2` → newer; non-`TKS` → not a kit; the typo error names the group (FR-007, SC-003) (verified: `cargo test -p toku-core --lib recovery_kit` passed, 10 tests in 2.3 s. Test vectors computed by a separate Python implementation of the format contract. Deviation: the exhaustive check runs at symbol level for 1,000 keys and through `decode` on typed strings for 50 keys, to keep the debug-build run fast)
- [X] T020 [P] [US1] Tests in `crates/toku-core/src/sync_enrollment.rs`: `nothing_before_turn_on` (FR-001), `failed_look_never_creates` (FR-003, invariant 1), `create_generates_key_identity_and_check_value` (FR-004), store before publish (invariant 2), `created` → *awaiting_kit_confirmation* with `show_kit`, `kit_confirmed` → *enrolled* with `start_sync`, `refresh` in *awaiting_kit_confirmation* returns `lookup_key` and `show_kit`, failed `key_stored`/`created` stays *creating* with a reason (verified: `cargo test -p toku-core --lib sync_enrollment` passed, 15 tests; 9 new tests failed first)
- [X] T021 [P] [US1] Test `kit_renders_only_until_confirmed` in `crates/toku-ffi/src/enrollment.rs`: render succeeds in *awaiting_kit_confirmation* only, shows the short library id per `data-model.md` *Library identity*, and errors with "already shown" after confirmation (FR-008, D2 A) (verified: `cargo test -p toku-ffi --lib enrollment` passed, 6 tests, including `kit_renders_only_until_confirmed` and `a_refused_kit_says_why_without_echoing_it`)
- [X] T022 [P] [US1] Tests `RecoveryKitViewModelTests` in `toku-apple/TokuKit/Tests/TokuKitTests/RecoveryKitViewModelTests.swift`: "continue" stays disabled until the kit was saved, printed, or shared and the reader confirmed; confirming sends `kit_confirmed` once (D3 A) (verified: `swift test --filter RecoveryKit` passed, 4 tests, including an end-to-end run through the driver and fakes. Deviation: the view model lives in `toku-apple/TokuKit/Sources/TokuKit/ViewModels/RecoveryKitViewModel.swift`, because `TokuKitTests` can't depend on `TokuKitUI`)
- [X] T023 [P] [US1] Scenario `first_device_creates_one_library` in `crates/toku-core/tests/enrollment_scenarios.rs` (verified: `cargo test -p toku-core --test enrollment_scenarios` passed; the kit the reader kept decodes to the stored key, which verifies against the published library)

### Implementation for User Story 1

- [X] T024 [US1] Implement the kit codec and document in `crates/toku-core/src/crypto/recovery_kit.rs` per research R1, `data-model.md` *Recovery kit.code* and *Recovery kit.document*, and the format contract (text and HTML; no account, server, or Apple ID) (depends on T019) (verified: T019 tests pass)
- [X] T025 [US1] Implement the creation transitions in `crates/toku-core/src/sync_enrollment.rs` (rows `off` + `remote none` through `kit_confirmed`, failures, `refresh` while *creating* or *awaiting_kit_confirmation*) per the data-model transition table, creating `data-model.md` *Library identity* (D5 A) and recording *Enrollment state.attempt_id* and *Enrollment state.kit_confirmed_at* (depends on T020, T010) (verified: T020 and T023 pass; a relaunch in `awaiting_kit_confirmation` reads the key back, then shows the kit)
- [X] T026 [US1] Implement `toku_recovery_kit_render` and `toku_recovery_kit_decode` in `crates/toku-ffi/src/enrollment.rs`; regenerate `crates/toku-ffi/toku.h` (depends on T021, T024) (verified: T021 tests pass; `toku.h` regenerated. Revision recorded in plan.md: decode writes an error JSON with the reason)
- [X] T027 [P] [US1] Implement `toku-apple/TokuKit/Sources/TokuKit/Sync/KeychainSyncKeyStore.swift` with exactly the attributes in `data-model.md` *Keychain item* (synchronizable set on every query, data protection keychain, `AfterFirstUnlock`), mapping every `OSStatus` failure to an error that never contains key bytes; used only in signed builds (research R6, R9) (verified: compiles in TokuKit and both app builds; exercised only on signed builds, under #297)
- [X] T028 [US1] Implement `RecoveryKitViewModel` and `RecoveryKitView` in `toku-apple/TokuKit/Sources/TokuKitUI/RecoveryKitView.swift`: shows the rendered kit once, offers save, print, and share, and a confirm step that sends `kit_confirmed` (D2 A, D3 A); VoiceOver labels and Dynamic Type (N-07) (depends on T022, T026) (verified: `swift test --filter RecoveryKit` passed; macOS and iOS Simulator app builds succeeded. Save via file exporter, share via `ShareLink`; on iPhone the share sheet includes Print)

**Checkpoint**: US1's independent test passes; `cargo test -p toku-core recovery_kit sync_enrollment` and `swift test --filter RecoveryKit` pass.

---

## Phase 4: User Story 2 - A second device joins the same library on its own (Priority: P1)

**Goal**: A device finds the existing library, waits for or receives the key, verifies it, and joins; never a second library; populated libraries are refused.

**Independent Test**: In the simulated world, an empty second device turns on sync while the key's delivery is delayed: it stays *awaiting_key* without creating anything, then enrolls when the key arrives (spec US2).

### Tests for User Story 2

- [X] T029 [P] [US2] Tests in `crates/toku-core/src/sync_enrollment.rs`: `remote library` on an empty library → *awaiting_key* with `lookup_key`; `keychain found` that verifies → *enrolled*; found but not verifying → *awaiting_key* with `key_belongs_to_other_library`; `not_found` → user actions `enter_kit`, `turn_off`; `created exists` → `delete_key(own)` then join (FR-005); `populated_join_refused` → *join_refused* with no actions (FR-012) (done: 6 unit tests in sync_enrollment::tests pass)
- [X] T030 [P] [US2] Scenarios in `crates/toku-core/tests/enrollment_scenarios.rs`: `simultaneous_first_enrollment` (both orders of arrival), `delayed_key_delivery` (past launch and foreground, never creates), `populated_join_refused`, `interruption_after_each_step` (quit after each of persist, `store_key`, `create_remote`; the next `refresh` resumes the same attempt) (FR-005, FR-012, FR-014, SC-001) (done: 4 US2 scenarios pass (6/6 in enrollment_scenarios))
- [X] T031 [P] [US2] Test in `crates/toku-db/tests/enrollment.rs`: `library_has_books` ignores deleted books and is true for one live book (done: library_has_books_ignores_deleted_books passes)
- [X] T032 [P] [US2] Test in `EnrollmentDriverTests.swift`: launch, foreground, and an account-change notification each send `refresh` (done: testLaunchForegroundAndAccountChangeRefresh passes)

### Implementation for User Story 2

- [X] T033 [US2] Implement the join, race-loss, populated-refusal, and interrupted-attempt transitions in `crates/toku-core/src/sync_enrollment.rs` (invariants 1, 3, 5) (depends on T029, T030) (done: join/lose_race/enroll + AwaitingKey rows; 21 unit tests pass)
- [X] T034 [US2] Make `library_has_books` count only non-deleted books in `crates/toku-db/src/enrollment.rs` (depends on T031) (done: query filters deleted_at IS NULL; T031 passes)
- [X] T035 [US2] Send `refresh` on launch, on returning to the foreground, and on `ICloudAccountObserver.changes` in `toku-apple/TokuKit/Sources/TokuKit/Sync/EnrollmentDriver.swift` (depends on T032) (done: start() observes changes then refreshes; refresh() on foreground)

**Checkpoint**: US1 and US2 independent tests pass; `cargo test -p toku-core --test enrollment_scenarios` passes for the scenarios so far.

---

## Phase 5: User Story 3 - Recover on a new device with the recovery kit (Priority: P1)

**Goal**: A device without the key enrolls from a typed kit after verification; mistyped, newer, or other-library kits change nothing.

**Independent Test**: In the simulated world with an empty Keychain, the library's kit enrolls the device; a one-character change is rejected before any remote call; another library's kit is rejected after verification; state and Keychain are unchanged after each rejection (spec US3).

### Tests for User Story 3

- [X] T036 [P] [US3] Tests in `crates/toku-core/src/sync_enrollment.rs`: `kit_entered` that verifies → *enrolled* with `store_key` and `start_sync`; `unverified_key_is_rejected` and `kit_for_other_library_rejected` (`kit_wrong_library`, no actions); newer-version kit → `kit_newer_version` (FR-006, FR-007, SC-003) (done: 5 kit unit tests pass)
- [X] T037 [P] [US3] Scenarios `recover_with_kit_on_fresh_device` and `wrong_kit` in `crates/toku-core/tests/enrollment_scenarios.rs` (done: recover_with_kit_on_fresh_device and wrong_kit pass (8/8 scenarios))
- [X] T038 [P] [US3] Test in `EnrollmentDriverTests.swift`: a typo is reported from decode without calling the remote or the Keychain (done: testATypoIsReportedWithoutCallingAnyService passes)

### Implementation for User Story 3

- [X] T039 [US3] Implement the `kit_entered` transitions in `crates/toku-core/src/sync_enrollment.rs` (depends on T036, T037) (done: AwaitingKey + kit_entered rows; toku-core suite passes)
- [X] T040 [US3] Add `submitKit(_:)` to `toku-apple/TokuKit/Sources/TokuKit/Sync/EnrollmentDriver.swift`: decode through the FFI, map decode errors to their reasons, otherwise apply `kit_entered` with the key handle (depends on T038, T026) (done: submitKit(_:) + kitProblem/RecoveryKitError.reason; testAKitEnrollsADeviceWithoutTheKey passes)

**Checkpoint**: US1 to US3 independent tests pass.

---

## Phase 6: User Story 4 - Signing out of iCloud never loses or leaks the library (Priority: P2)

**Goal**: Account loss or change pauses sync with local data and pending changes kept; the original account resumes; another account is used only by explicit choice (D4 B).

**Independent Test**: In the simulated world, sign out, sign into another account, and back on an enrolled device with pending changes: it pauses, keeps everything, sends nothing to the other account, and resumes on the original (spec US4).

### Tests for User Story 4

- [X] T041 [P] [US4] Tests in `crates/toku-core/src/sync_enrollment.rs`: unavailable statuses → *paused* (`account_unavailable`) with `stop_sync`; another account → *paused* (`account_changed`) recording `data-model.md` *Enrollment state.observed_account_id*; the bound account again → `look_remote`; an environment different from the binding pauses (FR-009); `start_new_library` from `account_changed` → *creating* in the new account with a new identity and key (D4 B); `remote none` while *enrolled* → *paused* (`library_missing`) and `start_new_library` from there (FR-013) (done: 7 US4 unit tests pass (34 in sync_enrollment))
- [X] T042 [P] [US4] Scenarios in `crates/toku-core/tests/enrollment_scenarios.rs`: `sign_out_and_back_in`, `other_account_new_library`, `account_or_environment_mismatch_pauses`, `library_missing_then_start_new` (FR-009, FR-010, FR-013) (done: sign_out_and_back_in, other_account_new_library, account_or_environment_mismatch_pauses, library_missing_then_start_new pass)

### Implementation for User Story 4

- [X] T043 [US4] Implement the pause, resume, account-change, environment-mismatch, library-missing, and `start_new_library` transitions in `crates/toku-core/src/sync_enrollment.rs` (invariants 4, 5) (depends on T041, T042) (done: pause/resume/account/env/library-missing/start_new_library rows; plan Revision 3)

**Checkpoint**: US1 to US4 independent tests pass.

---

## Phase 7: User Story 5 - Turning sync off and on again returns to the same library (Priority: P2)

**Goal**: Turning sync off keeps the library, the key, and the binding; turning it on again rejoins the same library even though the device holds books.

**Independent Test**: In the simulated world, turn sync off on an enrolled device, add a book, turn it on: it rejoins the same library after verifying the key, the edit is pending, and the remote still holds one library (spec US5).

### Tests for User Story 5

- [X] T044 [P] [US5] Tests in `crates/toku-core/src/sync_enrollment.rs`: `turn_off` from every bound state → *off* with `stop_sync`, keeping `data-model.md` *Enrollment state.library_id* as the last bound library and no `delete_key`; `turn_on` then `remote library(L)` with the last bound `L` → *awaiting_key* even when the library holds books, while a different `L` is refused (done: turn_off_keeps_the_binding_and_the_key, turning_on_again_rejoins_the_last_library_even_with_books pass)
- [X] T045 [P] [US5] Scenario `sync_off_and_on` in `crates/toku-core/tests/enrollment_scenarios.rs` (edits made while off remain pending after rejoining; FR-011) (done: sync_off_and_on and sync_off_before_confirming_the_kit pass (14/14 scenarios))

### Implementation for User Story 5

- [X] T046 [US5] Implement `turn_off` and the rejoin exception in `crates/toku-core/src/sync_enrollment.rs` and keep the last bound library in `crates/toku-db/src/enrollment.rs` (research R10) (depends on T044, T045) (done: turn_off row + rejoin/resume_creation in join; toku-db turning_off_keeps_the_last_bound_library passes)

**Checkpoint**: All five user stories pass their independent tests.

---

## Phase 8: Polish & Cross-Cutting Concerns

- [X] T047 Add `crates/toku-ffi/tests/no_secret_leaks.rs`: run the creation, join, kit, and account scenarios through the FFI with logging enabled, then scan captured logs, every JSON output, `toku_last_error` texts, the database file, a canonical backup, and the exports for the key in hex, base64, and base32 and for the kit code (FR-015, SC-005) (done: src/no_secret_leaks.rs (unit-test module: the crate builds only cdylib/staticlib, so tests/ cannot link it; the FFI has no logger, so outputs and toku_last_error texts are scanned); 2 tests pass)
- [X] T048 [P] Add a section to `docs/recovery.md` on iCloud sync: what the recovery kit is, that it's shown once, what toku and Apple can and can't recover, and how a kit is checked against the library; keep the relay section and mark it as the dormant self-hosted relay (done: docs/recovery.md iCloud recovery kit section, relay sections nested under Self-hosted relay (dormant); markdownlint clean)
- [X] T049 [P] Note in `toku-apple/README.md` that the Keychain store and CloudKit services are only used in signed builds and that tests use fakes (research R9) (done: toku-apple/README.md Sync enrollment services subsection; markdownlint clean)
- [X] T050 Run `cargo fmt --all -- --check`, `cargo clippy` on the active package set with `-D warnings`, the full active-package `cargo test`, `swift test` in `toku-apple/TokuKit`, and the macOS and iOS app builds; fix anything that fails (done: cargo fmt --all -- --check ok; clippy on ACTIVE_PACKAGES --all-targets -D warnings clean; cargo test on ACTIVE_PACKAGES 743 passed 0 failed; swift test 101 passed; macOS (ad-hoc) and iOS Simulator app builds succeeded)

---

## Dependencies & Execution Order

### Phase Dependencies

- **Setup (Phase 1)**: no dependencies.
- **Foundational (Phase 2)**: after Setup; blocks every story. Within it, tests T004–T009 first, then T010–T018 (T013 after T011–T012; T014 after T013; T017 after T015–T016; T018 after T011).
- **User stories (Phases 3–7)**: after Phase 2. US1 is the MVP. US2–US5 add transitions to the same `sync_enrollment.rs`, so their implementation tasks are sequential in practice even though their tests can be written in parallel.
- **Polish (Phase 8)** and **Verification (Phase 9)**: after the stories that are in scope.

### User Story Dependencies

- **US1 (P1)**: after Phase 2.
- **US2 (P1)**: after Phase 2; its race-loss path reuses US1's creation states (T025).
- **US3 (P1)**: after Phase 2 and T026 (kit decode over the FFI).
- **US4 (P2)**: after Phase 2; `start_new_library` reuses US1's creation transitions (T025).
- **US5 (P2)**: after Phase 2; the rejoin exception uses US2's join path (T033).

### Within Each User Story

- Tests first and failing, then core transitions, then db/FFI, then Swift.
- A story is done when its independent test and checkpoint commands pass.

## Parallel Example: Foundational

```bash
# Tests in different files, together:
Task: "T004/T005 crypto tests in crates/toku-core/src/crypto.rs"
Task: "T006 state-machine type tests in crates/toku-core/src/sync_enrollment.rs"
Task: "T007 persistence tests in crates/toku-db/tests/enrollment.rs"
Task: "T008 FFI tests in crates/toku-ffi/src/enrollment.rs"
Task: "T009 driver tests in toku-apple/TokuKit/Tests/TokuKitTests/EnrollmentDriverTests.swift"
```

## Parallel Example: User Story 1

```bash
Task: "T019 recovery kit tests in crates/toku-core/src/crypto/recovery_kit.rs"
Task: "T021 render test in crates/toku-ffi/src/enrollment.rs"
Task: "T022 kit view model tests in toku-apple/TokuKit/Tests/TokuKitTests/RecoveryKitViewModelTests.swift"
Task: "T027 KeychainSyncKeyStore in toku-apple/TokuKit/Sources/TokuKit/Sync/KeychainSyncKeyStore.swift"
```

## Implementation Strategy

### MVP First (User Story 1 Only)

1. Phase 1 and Phase 2.
2. Phase 3 (US1): a first device can create the library and the kit.
3. Stop and validate with US1's independent test and checkpoint commands.

### Incremental Delivery

1. Foundation → US1 (create) → US2 (join) → US3 (kit recovery): together these meet R-15's core and unblock #274/#275.
2. US4 (account changes) and US5 (off/on) complete the state machine.
3. Polish and verification.

## Notes

- [P] tasks touch different files and don't depend on unfinished tasks.
- Nothing in this feature is reachable from the app's screens until #275 wires the sync toggle; don't add a changelog entry until then.
- Never use real keys, kits, or account identifiers in fixtures or examples.

## Completion rules

- Tick a task only after its check passes, and note the evidence on the task
  line, for example `- [x] T012 … (verified: cargo test -p core passed)`.
- If the implementation contradicts the plan, stop and propose a revision for
  the plan's "Revisions" section instead of changing the design silently.
- Follow the repository's Git policy; don't commit unless `AGENTS.md` allows
  it.

## Phase 9: Verification and documentation

- [X] TV01 Fill the plan's Verification table with each command, result, and evidence (done: plan Verification table filled from commands run 2026-12-22; SC-004 and on-device checks Blocked: #297)
- [X] TV02 Update directly related documentation and the changelog's Unreleased section (done: docs/recovery.md, toku-apple/README.md, data-model.md and plan Revision 3 updated; no CHANGELOG entry per tasks.md note (not reachable until #275))
- [X] TV03 Update the release contract or issue checklists only as far as the evidence supports (done: no change to docs/release-alpha.md: R-15 also needs #275 and #297; both #273 acceptance criteria are evidenced (enrollment_scenarios 14 passed, no_secret_leaks 2 passed) and can be ticked when this work merges)
