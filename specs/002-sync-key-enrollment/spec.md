# Feature Specification: Sync key, recovery kit, and enrollment

**Feature Branch**: Not used (Spec Kit's Git extension is not installed; see `AGENTS.md`)

**Created**: 2026-12-21

**Status**: Accepted 2026-12-21 (decisions D1 to D5 recorded below).

**Input**: User description: "Spec issue #273 (feat(crypto): sync key in iCloud Keychain, versioned recovery kit, and enrollment state machine). On sync opt-in, generate a random 256-bit sync key, store it in iCloud Keychain, and back it up with a versioned recovery kit verified against the library before adoption. Enrollment is an explicit state machine: new remote library, existing remote with a verified key, existing remote awaiting the key or kit, unavailable or changed account; bind the key, pending outbox, and change tokens to library id + iCloud account + container environment; pause on mismatch without deleting local data or uploading to the new account. Local use needs no key. Tests: simultaneous first enrollment on two devices, delayed Keychain delivery, wrong kit, sign-out/in, sync off/on — none lose or duplicate a library. The key is never logged or written outside the Keychain and the user-exported kit. Trace to R-15 (and R-01, R-11), ADR-017 D-05 and D-06."

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Turn on sync on the first device and keep a recovery kit (Priority: P1)

The reader turns on sync on their iPhone for the first time. toku creates the library's sync key, keeps it in their iCloud Keychain, and gives them a recovery kit to save. From then on the library is the one synced library for their iCloud account.

**Why this priority**: Nothing else in sync (J9, J10) can start without a key that belongs to exactly one library. The kit is the only way back that doesn't depend on Apple, so it must exist from the first moment the library leaves the device.

**Independent Test**: With a simulated iCloud Keychain and a simulated remote that holds no toku library, turn on sync on one device: the device ends enrolled in a new library, the Keychain holds one key for that library, the remote holds a non-secret check value for it, the recovery kit decodes to the same key, and the key appears nowhere else on disk or in logs.

**Acceptance Scenarios**:

1. **Given** a library that has never synced and an iCloud account with no toku library, **When** the reader turns on sync, **Then** a new random sync key and a new library identity are created, the key is stored in iCloud Keychain for that library, and the library becomes discoverable to the reader's other devices with a check value that proves a key belongs to it without revealing the key.
2. **Given** sync was just turned on, **When** the creating device finishes enrolling, **Then** the reader is shown the recovery kit once and must save, print, or share it and confirm before sync starts (D2, D3), and the kit verifies against the library.
3. **Given** a reader who has never turned on sync, **When** they use toku in any way, **Then** toku never reads or writes the Keychain, never contacts iCloud, and never asks for an Apple ID (R-01).

---

### User Story 2 - A second device joins the same library on its own (Priority: P1)

The reader turns on sync on their Mac. toku finds the library their iPhone created, picks up the key from iCloud Keychain, confirms it belongs to that library, and joins it, without asking the reader to type anything. If the key hasn't reached the Mac yet, the Mac waits for it (or for the kit) and never starts a second library.

**Why this priority**: Two devices on one library is the alpha's sync promise (J9). Creating a second library because the key arrived late, or because both devices started at once, splits the reader's data, which is the failure this feature exists to prevent (ADR-017 D-05: a missing Keychain item never means "new library").

**Independent Test**: With a simulated remote holding a library and a simulated Keychain that delivers its key after a delay, turn on sync on an empty second device: it waits in "awaiting key" without creating anything remote, then, when the key arrives, verifies it and enrolls in the existing library.

**Acceptance Scenarios**:

1. **Given** the reader's iCloud account holds a toku library and this device's Keychain holds its key, **When** the reader turns on sync on an empty library, **Then** the device verifies the key against the library and enrolls in it with no input from the reader.
2. **Given** the account holds a toku library but this device's Keychain doesn't have its key yet, **When** the reader turns on sync, **Then** the device waits for the key, offers to enter the recovery kit instead, checks for the key again on launch and on returning to the foreground, and never creates a new library.
3. **Given** two devices that turn on sync at the same moment on an account with no toku library, **When** both finish, **Then** exactly one library exists for the account, both devices are enrolled in it (or the second is waiting for its key), and neither device lost local data.
4. **Given** the account holds a toku library and this device's library already holds books, **When** the reader turns on sync, **Then** joining is refused with an explanation, the local library is unchanged, and nothing is uploaded (R-11: joining a second populated library is refused without data loss).

---

### User Story 3 - Recover on a new device with the recovery kit (Priority: P1)

The reader sets up a new iPhone where the key isn't available (iCloud Keychain off, or it never synced). They enter the recovery kit; toku checks it against their synced library and, if it matches, enrolls the device in it. A wrong kit is refused and changes nothing.

**Why this priority**: R-15 and J10 require recovery without Apple-side escrow. The kit is useless if a mistyped or wrong kit can be adopted, because adopting a wrong key would make the library unreadable on that device.

**Independent Test**: With a simulated remote holding a library and an empty Keychain: entering the library's kit enrolls the device; entering a kit with one character changed is rejected before any check; entering a valid kit for a different library is rejected after the check; the device's state and Keychain are unchanged after each rejection.

**Acceptance Scenarios**:

1. **Given** a device awaiting the key for the account's library, **When** the reader enters that library's recovery kit, **Then** toku verifies it against the library, stores the key in iCloud Keychain, and enrolls the device.
2. **Given** a kit with a typo, **When** the reader enters it, **Then** toku reports that the kit is mistyped (naming the group where possible) without contacting iCloud.
3. **Given** a well-formed kit for a different toku library, **When** the reader enters it, **Then** toku reports that it belongs to another library, and nothing is stored or changed.
4. **Given** a kit from a newer toku version, **When** the reader enters it, **Then** toku asks them to update the app and changes nothing.

---

### User Story 4 - Signing out of iCloud never loses or leaks the library (Priority: P2)

The reader signs out of iCloud, or signs in with a different Apple ID, on a device that syncs. Sync pauses. The library and any changes not yet sent stay on the device, and nothing is sent to the other account. Signing back into the original account resumes sync where it stopped.

**Why this priority**: Account changes are uncommon but are where data goes to the wrong place or gets wiped. R-15 requires that sign-out pauses sync without deleting or re-uploading local data.

**Independent Test**: Simulate sign-out, sign-in to a different account, and sign-in back to the original account on an enrolled device with pending changes: the device pauses, keeps its library and pending changes, sends nothing to the second account, and resumes with the same pending changes on the original account.

**Acceptance Scenarios**:

1. **Given** an enrolled device with unsent changes, **When** the reader signs out of iCloud, **Then** sync pauses with an explanation, and the library and unsent changes stay on the device.
2. **Given** that paused device, **When** the reader signs into a different Apple ID, **Then** sync stays paused, nothing is read from or sent to that account automatically, and the reader can wait for the original account, turn sync off, or explicitly choose to sync this library with the new Apple ID as a new library there (D4).
3. **Given** that paused device, **When** the reader signs back into the original Apple ID, **Then** sync resumes in the same library and sends the changes that were pending.

---

### User Story 5 - Turning sync off and on again returns to the same library (Priority: P2)

The reader turns sync off on one device for a while and later turns it back on. The device keeps its library while sync is off, and turning sync on again puts it back in the same synced library, without a second library and without duplicating books.

**Why this priority**: Toggling sync is a normal action; it must not be a way to fork or duplicate the library.

**Independent Test**: On an enrolled device, turn sync off, edit a book, turn sync on: the device re-enrolls in the same library (verified key), the edit is queued for sending, and the remote still holds one library.

**Acceptance Scenarios**:

1. **Given** an enrolled device, **When** the reader turns sync off, **Then** it stops syncing, keeps its library, and leaves the key in iCloud Keychain so their other devices keep syncing.
2. **Given** a device on which sync was turned off, **When** the reader turns it on again, **Then** the device rejoins the same library (verifying the key again) and edits made while sync was off are sent.

### Edge Cases

- The iCloud Keychain holds a key for an older toku library that no longer exists in the account: that key is never used for a different library; the device treats the account as it is now.
- The remote library disappears while a device is enrolled (deleted from another device or from iCloud settings): the device pauses and offers an explicit "start a new synced library from this device"; it never recreates the library by itself.
- The device can't reach iCloud when the reader turns on sync: enrollment waits; toku never concludes "no library exists" from a failed or incomplete look.
- The app is quit or crashes midway through creating a library (key stored but library not yet published, or published but not yet confirmed): the next launch resumes or rolls back that same attempt and never ends with two libraries or a key for a library that doesn't exist.
- Development and TestFlight builds use different iCloud container environments: a key and state enrolled in one environment are never used in the other.
- The device restores from an encrypted backup (R-12): the restored library does not inherit an enrollment it didn't have; what restore does to enrollment is defined with the backup work (#287).
- The reader enters the kit with spaces, dashes, lowercase, or easily confused characters (O/0, I/1): accepted where unambiguous.
- iCloud Keychain is turned off on a signed-in device: the device can still enroll with the kit, and the key is kept on that device only until iCloud Keychain is on (see Assumptions).

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: Until the reader turns on sync, toku MUST NOT read or write the Keychain sync item, contact iCloud, or create a sync key or library identity (R-01, N-02).
- **FR-002**: Enrollment MUST be an explicit state machine with at least these states: *not enrolled*; *creating a new library*; *enrolled* (key verified); *awaiting key or kit*; *join refused* (this device's library holds books and the account already has a library); *paused: account unavailable*; *paused: account changed*; *paused: library missing*. Every state MUST define its allowed transitions, and tests MUST cover each transition.
- **FR-003**: toku MUST decide between "new library" and "join" only from a completed, positive look at the account; an unreachable account, an incomplete look, or a missing Keychain item MUST NOT lead to creating a library.
- **FR-004**: Creating a library MUST generate a random 256-bit sync key and a random library identity, store the key in iCloud Keychain (synchronizable) bound to that identity, and publish a non-secret check value with the library that lets a device verify a key without revealing it.
- **FR-005**: When two devices try to create a library for the same account at the same time, exactly one library MUST result; the other device MUST discard its unpublished key and identity and continue as a joining device, without losing local data. (The atomic "create only if none exists" step belongs to the transport, #275; this feature defines and tests the behavior with a simulated remote.)
- **FR-006**: A key from iCloud Keychain or from a recovery kit MUST be verified against the library's check value before it is adopted; a key that fails verification MUST be rejected with no change to state, Keychain, or local data.
- **FR-007**: The recovery kit's code MUST encode the 256-bit sync key with a format version and a typo-detecting checksum; decoding MUST reject unknown versions and detect any single-character error and any swap of two adjacent characters before contacting iCloud. The kit document also shows the library identity and creation date, so the reader can tell kits apart. Its written form follows D1.
- **FR-008**: The creating device MUST show the recovery kit once, when the library is created, and offer to save, print, or share it; sync MUST NOT start until the reader confirms they kept it (D3). The kit MUST NOT be shown again later (D2); a reader who loses it relies on iCloud Keychain and their other devices.
- **FR-009**: The sync key, the pending outgoing changes, and the sync position MUST be bound to the library identity, the iCloud account (as an opaque identifier), and the container environment; any mismatch MUST pause sync, keep local data and pending changes, and send nothing.
- **FR-010**: Signing out of iCloud MUST pause sync without deleting local data or pending changes; signing back into the same account MUST resume with them; on a different account the reader MAY explicitly choose to sync this library with that account, which enrolls it there as a new library with a new key, identity, and kit and leaves the original account's library untouched (D4); without that choice the different account MUST never receive this library's data.
- **FR-011**: Turning sync off on a device MUST stop sync there, keep the local library, and keep the key in iCloud Keychain; turning it on again MUST rejoin the same library after verifying the key, without creating a library or duplicating any book.
- **FR-012**: A device whose library holds any book MUST NOT join an existing library; it MUST explain why and leave the local library and the remote unchanged (R-11). (Merging two populated libraries is out of scope.)
- **FR-013**: If the enrolled library is missing from the account, the device MUST pause and offer "start a new synced library from this device" as an explicit action; it MUST NOT recreate it on its own.
- **FR-014**: An interrupted enrollment (quit, crash, or loss of network at any step) MUST resume or roll back on the next launch and MUST never leave two libraries, or a stored key without a library.
- **FR-015**: The sync key MUST NOT appear in logs, crash reports, error messages, the database, backups, exports, or files other than the iCloud Keychain item and a kit the reader saves; key material MUST be cleared from memory after use, including across the boundary between the shared core and the app.
- **FR-016**: The sync key MUST be independent of the database key used for encryption at rest: neither is derived from, wraps, or replaces the other (ADR-017 D-06; #276).
- **FR-017**: Key generation, kit encoding and decoding, verification, and the enrollment state machine MUST live in the shared core so the iPhone and the Mac behave identically (N-03); the app holds only the Keychain and iCloud account glue.
- **FR-018**: Each enrollment state MUST report a reason and the actions available in it (for example: enter the recovery kit, wait for the key, turn sync off, start a new synced library), so the app can tell the reader what happened and what they can do next; tests MUST check the reason and actions for every state. The screens themselves are #275 and #277.
- **FR-019**: Every behavior in this spec MUST be testable without the Apple Developer Program, using a simulated Keychain, a simulated account, and a simulated remote; checks that need real iCloud Keychain delivery between devices are recorded under #297.

### Key Entities

- **Sync key**: a random 256-bit secret that encrypts and authenticates one library's sync changes; lives only in iCloud Keychain (and a kit the reader saves); belongs to exactly one library.
- **Library identity**: a random, non-secret identifier of one synced library, created with the library (per D5) and adopted by devices that join it.
- **Library check value**: non-secret data published with the library that proves whether a given key belongs to it, without revealing the key; versioned.
- **Recovery kit**: the reader's offline copy of the sync key: a code (format version, key, checksum) in a human-transcribable form (D1), plus the library identity and creation date printed alongside.
- **Enrollment binding**: the library identity, opaque iCloud account identifier, and container environment that a device's key, pending changes, and sync position belong to.
- **Enrollment state**: where a device is in the state machine (FR-002), stored locally with its binding so it survives relaunch.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: In every scripted scenario (simultaneous first enrollment on two devices, key delivery delayed past launch and foreground, wrong kit, mistyped kit, sign-out and sign-in, switch to another account and back, sync off and on, interruption at each enrollment step), the account ends with exactly one library and no device loses or duplicates a book or a pending change.
- **SC-002**: A device that has never turned on sync makes zero Keychain sync-item and iCloud requests across launch, import, add, edit, backup, and restore.
- **SC-003**: 100% of kits with one wrong character or two adjacent characters swapped are rejected before contacting iCloud, and 100% of valid kits for another library are rejected by verification.
- **SC-004**: A second device whose Keychain already has the key joins with no typing by the reader; a reader entering a kit by hand completes it in under 2 minutes.
- **SC-005**: Scanning logs, crash output, the database, backups, and exports produced by the test suite finds the sync key in none of them, in any encoding.

## Assumptions

- One reader, one Apple ID, two devices (release-alpha.md); one synced library per iCloud account.
- The CloudKit transport (#275) provides: a positive "does a toku library exist" look, an atomic "create only if none exists", and storage for the library identity and check value. Envelopes and seeding are #274, #275, and #277.
- The iCloud account identity and container environment are available to the app as opaque values (the user record identifier and the build's environment).
- If iCloud Keychain is off, the key can be kept on that device only (a non-synchronizable item) after kit entry, and moved to iCloud Keychain once it's on; the plan confirms this is allowed for the access group.
- Real iCloud Keychain delivery between devices, entitlements, and the access group `$(AppIdentifierPrefix)com.kafkade.toku` are checked under #297; ad-hoc Mac builds have no Keychain access group, so automated tests use a simulated Keychain.

## Traceability *(mandatory)*

- **Release requirements**: R-15 (enrollment states, Keychain or kit recovery, wrong kit rejected, sign-out pauses); R-01 (local use needs no key); R-11 (joining a second populated library is refused without data loss); R-13 (versioned kit and check value; unknown versions refused); N-01 (key never leaves the user's control); N-02; N-03; N-08 (no panics or key material across the FFI).
- **Issue**: #273
- **Related ADRs**: [ADR-017](../../docs/adr/017-iphone-mac-first-product-direction.md) D-05, D-06; [ADR-010](../../docs/adr/010-self-host-auth.md) (Secret Key and Emergency Kit, relay); [ADR-013](../../docs/adr/013-local-identity-key-bootstrap.md) (password wrapping, later); [ADR-016](../../docs/adr/016-at-rest-encryption.md) (database key is separate).

## Current behavior and evidence *(mandatory)*

| Surface | Current behavior | Source |
| --- | --- | --- |
| Sync key type | `SyncKey` holds 32 bytes, zeroed on drop, redacted in `Debug`; it is derived from a passphrase (Argon2id) and can be exported and re-imported as raw bytes. There's no random generation. | `crates/toku-core/src/crypto.rs` (`SyncKey`, `derive`, `from_exported_bytes`) |
| Key check | A verifier pattern exists for the at-rest key: `base64(nonce ‖ AES-256-GCM(key, constant))`, checked without storing the key. Nothing equivalent exists for sync. | `crates/toku-core/src/crypto.rs` (`make_db_verifier`, `verify_db_key`) |
| Kit codec | The Secret Key codec encodes 128 bits as `TK-` + 26 base32 characters + a 10-bit checksum (catches single typos and adjacent swaps). No 256-bit codec exists. | `crates/toku-core/src/crypto/secret_key.rs` |
| Kit document | `EmergencyKit` renders text and HTML for a relay account (email, server URL, Secret Key, warning about the server). | `crates/toku-core/src/emergency_kit.rs`; `docs/recovery.md` |
| Library identity | The only library id is `SyncConfig.library_id`, assigned by the relay server and kept in `config.toml` with `server`, `device_id`, and `device_name`. The database has `sync_device` but no library identity or enrollment state. | `crates/toku-core/src/config.rs`; `crates/toku-db/migrations/V12__sync.sql` |
| FFI | `toku_sync_init` enrolls with the relay (`server`, optional `passphrase`); push, pull, status, devices, and conflicts follow the relay model. | `crates/toku-ffi/src/lib.rs` (`toku_sync_init` and following) |
| App | `SyncSettingsView` shows a relay setup form (server URL, device name, optional passphrase). No Swift code touches the Keychain. | `toku-apple/TokuKit/Sources/TokuKitUI/SyncSettingsView.swift`; `TokuFFI.swift` (`syncInit`) |
| Entitlements | The signed iOS and Mac entitlements declare `keychain-access-groups` for this item; the ad-hoc Mac build used in CI and locally omits them. | `toku-apple/App/Toku-iOS.entitlements`, `Toku-macOS.entitlements`, `Toku-macOS-AdHoc.entitlements` |

## Data, security, and recovery *(mandatory)*

- **Persisted data and migrations**: New local enrollment state and binding (library identity, opaque account id, container environment, state) in the library database, through a new migration; existing libraries start *not enrolled*, and the relay `[sync]` config is left alone (the relay is dormant). The recovery kit and the check value are new versioned formats. Backups: whether enrollment state is backed up is decided with #287; the key is never in a backup.
- **Encryption, keys, and secrets**: The sync key is random (256 bits) and lives in iCloud Keychain, synchronizable, in the app's access group; the kit is the reader's offline copy. The check value reveals nothing about the key. Any failure to store, read, or verify the key leaves the device in a non-syncing state with local data intact; there's no plaintext fallback and no derived or default key.
- **Interruption and recovery**: Enrollment steps are recorded so a quit, crash, or network loss resumes or rolls back the same attempt (FR-014). A device that loses its key recovers it from iCloud Keychain or the kit; if both are lost and no device holds the key, the synced copy can't be read, but each device's local library stays intact and usable.
- **Privacy**: Logs and errors may name states and opaque identifiers (library identity, environment), never the key, the kit, or the account's Apple ID; nothing is sent anywhere except the check value and library identity to the reader's own iCloud.

## Out of scope

- The CloudKit transport, records, zones, and change tokens (#275); the encrypted whole-op envelope and the outbox/inbox (#274); seeding a fresh device and the recovery screens (#277); envelope version suspension (#278).
- Encryption at rest and its database key (#276).
- Wrapping the sync key with a password and Secret Key (ADR-013), key rotation, and revoking a lost device.
- Deleting the synced library from iCloud, more than one synced library per account, and sharing a library with another Apple ID.
- Merging two populated libraries (#212) and the self-hosted relay.

## Decisions

### D1: Recovery kit written form

- **Options**: A: text code with a version prefix, the key in base32 groups, and a checksum, extending today's `TK-` codec to 256 bits (about 57 characters: 52 for the key, plus prefix and checksum). B: a 24-word list (like BIP-39): easier to read aloud, longer to type, needs a word list. C: A plus a QR code on the printed kit, scanned with the iPhone camera.
- **Recommendation**: A. It reuses a tested design and is the smallest change; C is a natural follow-up because the camera scanner already exists for ISBNs, but scanning adds screens this issue doesn't need.
- **Status**: Decided 2026-12-21: A (text code with version prefix and checksum, extending the `TK-` codec to 256 bits). A QR code can follow as a separate issue.

### D2: Showing the kit again

- **Options**: A: shown once, at creation (ADR-017 D-06 wording). B: also viewable later from sync settings on any device that holds the key, after device authentication (Face ID, Touch ID, or passcode).
- **Recommendation**: B. The kit is the only recovery that doesn't depend on Apple; a reader who loses the first copy can make a new one while a device still has the key, and the key is already on that device. Choosing B means updating ADR-017's "shown once" wording.
- **Status**: Decided 2026-12-21: A (shown once, at creation; ADR-017 D-06 unchanged).

### D3: Confirming the kit is saved

- **Options**: A: sync starts only after the reader saves, prints, or shares the kit and confirms. B: the reader may skip; sync starts and settings keep a reminder until a kit is saved.
- **Recommendation**: B with D2 B: forcing a step before sync is friction for the common case (iCloud Keychain works), and a persistent reminder plus re-display covers the risk. With D2 A, choose A instead, because there's no later chance.
- **Status**: Decided 2026-12-21: A (sync starts only after the reader saves, prints, or shares the kit and confirms).

### D4: Signed into a different Apple ID

- **Options**: A: stay paused until the original account returns; the only other choice is turning sync off. B: also offer "sync this library with this Apple ID", which enrolls it as a new library in that account (new key and identity, new kit) and leaves the original account's library untouched.
- **Recommendation**: B. It's an explicit choice, nothing moves automatically, and it covers a reader who changes Apple IDs for good.
- **Status**: Decided 2026-12-21: B (also offer "sync this library with this Apple ID" as an explicit new library there).

### D5: When a library gets its identity

- **Options**: A: when sync is first turned on (created with the library) or adopted when joining. B: at first launch, for every library.
- **Recommendation**: A. B gives every local library an identity it doesn't need (R-01), and restored or copied libraries would share one, which the binding would then have to untangle.
- **Status**: Decided 2026-12-21: A (identity created when sync is first turned on, or adopted when joining).

## Approval

<!--
  Only the maintainer approves. Add a row only when the maintainer states the
  approval in the session, then update **Status** at the top
  (Draft → Accepted → Implemented). Accepting a spec doesn't authorize
  planning or implementation.
-->

| Date | Gate | Decision |
| --- | --- | --- |
| 2026-12-21 | Spec | Accepted, with D1: A, D2: A, D3: A, D4: B, D5: A. |
