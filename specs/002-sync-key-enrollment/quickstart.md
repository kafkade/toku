# Quickstart: validating sync key enrollment

How to show the feature works. Requirement checks are mapped one to one in
[plan.md](plan.md#verification); this guide is the order to run them in.

## Prerequisites

- The repository at the feature's head, Rust (MSRV 1.92), Xcode 26.
- For the app-side checks: `toku-apple/build-xcframework.sh` and `xcodegen generate` (see
  `toku-apple/README.md`).
- No Apple Developer Program membership needed except for step 5.

## 1. Core: kit, check value, state machine

```bash
cargo test -p toku-core recovery_kit      # round trip, every single error and adjacent swap, lenient input, versions, vectors
cargo test -p toku-core sync_key_check    # verifies for its library; wrong key or library fails; newer version reported
cargo test -p toku-core sync_enrollment   # every transition-table row, invariants 1–5
```

Expected: all pass. A failing invariant names the row and event.

## 2. Scenarios in a simulated world (SC-001)

```bash
cargo test -p toku-core --test enrollment_scenarios
```

Each scenario drives two simulated devices against one simulated remote and Keychain (delivery
delayed on demand) and ends by asserting: exactly one remote library, no book or pending change
lost or duplicated on either device, and the expected final states. Scenarios: simultaneous first
enrollment; delayed key (past launch and foreground); wrong kit; mistyped kit; sign-out/in;
switch to another account and back; D4 B (new library in the other account); sync off/on with
edits while off; library missing → start new; interruption after each creation step.

## 3. Persistence and secrets (SC-002, SC-005)

```bash
cargo test -p toku-db --test enrollment   # V27 migration, one-transaction transitions, absent row = off, not in backups/exports
cargo test -p toku-ffi enrollment         # handle lifecycle, JSON contract, no key/kit in outputs or toku_last_error
cargo test -p toku-ffi --test no_secret_leaks   # runs scenarios with logging on and scans logs, DB, backup, export for the key in hex/base64/base32
```

## 4. App glue (macOS host)

```bash
cd toku-apple/TokuKit && swift test --filter Enrollment
```

`EnrollmentDriver` with fake Keychain, account, and remote: executes actions in order, feeds
results back, never calls services before `turn_on` (SC-002), and the recovery kit view model
only allows "continue" after save/print/share and confirmation (D3 A).

## 5. On the owner's devices (#297; needs the Developer Program)

1. Signed builds on iPhone and Mac. Turn on sync on the iPhone with an empty iCloud account: the
   kit is shown once; sync starts only after confirming.
2. Turn on sync on the Mac (empty library): it joins without typing once the key arrives.
3. Erase/reinstall the Mac app with iCloud Keychain off: enter the kit; a one-character change is
   rejected as a typo; the real kit enrolls.
4. Sign out of iCloud on the Mac: sync pauses; local library intact; sign back in: resumes.

Record results in the plan's Verification table; until then those rows read "Blocked: #297".
