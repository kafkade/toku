# Research: Sync key, recovery kit, and enrollment

Spec: [spec.md](spec.md). Each item: decision, rationale, alternatives. Code facts were read from
the repository on 2026-12-21; platform facts come from a sourced research pass (links inline),
with confidence noted where Apple doesn't document a guarantee.

## R1: Recovery kit code and checksum (D1 A)

- **Decision**: `TKS1-` + the 256-bit key as 52 RFC 4648 base32 characters + 2 check characters,
  grouped in fives. Check characters are a two-symbol linear code over GF(32) with the primitive
  polynomial `x⁵ + x² + 1` (α = 2, order 31): `c1 = Σ sᵢ`, `c2 = Σ αⁱ·sᵢ` (addition is XOR).
  Lenient input: case-insensitive, spaces and dashes ignored, `0→O`, `1→I`, `8→B`.
- **Rationale**: SC-003 needs *every* single-character error and adjacent swap caught. A
  substitution changes `c1`; swapping unequal neighbours `sᵢ, sᵢ₊₁` changes `c2` by
  `(αⁱ + αⁱ⁺¹)(sᵢ + sᵢ₊₁) ≠ 0` because consecutive powers of α differ. A scratch check during
  planning found 0 misses in 345,063 single errors and adjacent swaps (including in the check
  characters); the tests make that exhaustive per key. Same length (10 bits) as today's `TK-`
  checksum.
- **Alternatives**: Reusing the `TK-` checksum (truncated SHA-256, 10 bits): misses about 1 in
  1,024 errors, so it can't meet SC-003 (and the 128-bit Secret Key keeps its own format,
  unchanged). A 24-word list (D1 B) or a QR code (D1 C): not chosen; QR can follow later.

## R2: Generating the key

- **Decision**: `SyncKey::generate()` fills 32 bytes from `getrandom` (already a `toku-core`
  dependency), returning an error, not panicking, if the OS RNG fails.
- **Rationale**: Same source and error style as `SecretKey::generate` and `generate_salt`.
- **Alternatives**: Deriving from a passphrase (today's `SyncKey::derive`): not a random key;
  kept for the CLI and backups, unchanged.

## R3: Library check value

- **Decision**: `kc1.` + base64(nonce ‖ AES-256-GCM(key, constant `toku-sync-key-check-v1`,
  AAD `kind=sync-key-check,v=1,library=<uuid>`)), generalizing the existing
  `make_db_verifier` / `verify_db_key` pattern with the library id in the AAD.
- **Rationale**: Reuses tested code and crates (`aes-gcm`, `base64`); binding the library id in
  the AAD makes a valid key for another library fail; GCM authentication gives a constant-time
  verdict and reveals nothing about the key. The version prefix lets a newer format be reported
  as "made by a newer toku" rather than "wrong key".
- **Alternatives**: A hash of the key (SHA-256 with a domain tag): workable, but a second,
  untested construction. HMAC/HKDF: needs new crates. Storing nothing and test-decrypting a
  sync op: couples enrollment to #274's envelope and fails for an empty library.

## R4: Where the state machine lives and how it talks to the app

- **Decision**: A pure state machine in `toku-core` (`sync_enrollment` module: states, events,
  actions, transition function), persisted by `toku-db` in one transaction per transition, and
  exposed over `toku-ffi`. The app executes the **actions** the core returns (Keychain, account,
  remote) and reports their results as **events**. Contract:
  [contracts/enrollment-ffi.md](contracts/enrollment-ffi.md).
- **Rationale**: FR-017 / N-03 keep decisions in the shared core; every scenario in SC-001 can
  run as a fast Rust test against a simulated world (two devices, a shared remote, a Keychain
  with delayed delivery) on all CI platforms. Swift stays glue: it never decides "new library".
- **Alternatives**: A Swift coordinator owning the logic: duplicates decisions outside the core
  and can only be tested on Apple hosts. Rust calling the Keychain/CloudKit directly: not
  possible across the FFI without callbacks, and ADR-017 D-05 puts CloudKit in Swift.

## R5: Keeping the key out of the wrong places across the FFI

- **Decision**: An opaque `TokuSyncKey` handle (like `TokuBackupKey`): created by
  `toku_sync_key_generate`, `toku_sync_key_from_bytes` (Keychain read), or kit decode; freed with
  `toku_sync_key_free` (zeroizes). Raw bytes leave Rust only through
  `toku_sync_key_export(handle, out, len)` into a caller buffer, used solely to write the Keychain
  item. JSON outputs, `toku_last_error`, and logs never contain key material; kit text crosses
  only through `toku_recovery_kit_render`. Swift writes the bytes into the Keychain from a
  `Data` it doesn't keep, and overwrites its buffer afterwards (best effort; Swift can't
  guarantee zeroing, recorded as a limitation).
- **Rationale**: FR-015, N-08 (`ffi_guard`, no panics); one way out for raw bytes makes the
  "never logged" test simple (SC-005).
- **Alternatives**: Passing the key as a hex/base64 string in JSON: strings are copied and logged
  easily. Keeping the key only in Swift: then Rust would need it for every encrypt/decrypt call
  anyway (#274).

## R6: The Keychain item

- **Decision**: One generic-password item per (environment, library): service
  `com.kafkade.toku.sync-key`, account `<environment>:<library_id>`, access group
  `$(AppIdentifierPrefix)com.kafkade.toku`, `kSecAttrSynchronizable = true` (also set in every
  query), `kSecUseDataProtectionKeychain = true`, accessibility `kSecAttrAccessibleAfterFirstUnlock`.
  Wrapped in a Swift `SyncKeyStore` protocol with a Keychain implementation and an in-memory fake.
  The real implementation is only used in signed builds (see R9).
- **Rationale**:
  - Queries must set `kSecAttrSynchronizable` (true or Any), or synchronizable items aren't found;
    `ThisDeviceOnly` accessibility classes aren't allowed with synchronizable items
    ([kSecAttrSynchronizable](https://developer.apple.com/documentation/security/ksecattrsynchronizable)).
    `AfterFirstUnlock` keeps the key readable for future background sync; foreground-only would
    allow `WhenUnlocked` (both are compatible).
  - With iCloud Keychain off, synchronizable items are still stored and read locally and sync
    once it's on (medium confidence; [Apple engineer](https://developer.apple.com/forums/thread/676891)).
    So the spec's assumption about iCloud Keychain being off needs no separate device-only item:
    the same item works and syncs later. Checked on devices under #297.
  - Delivery to another device has no bound and no notification
    ([Apple engineer](https://developer.apple.com/forums/thread/744347)): the core re-checks on
    `refresh` (launch, foreground, `CKAccountChanged`); the "awaiting key" state offers the kit.
  - On sign-out the user may keep Keychain items locally, and retained data can merge into a
    later account ([Apple](https://support.apple.com/en-us/109016)). So the Keychain can't be
    trusted to separate accounts: the binding (FR-009) and check-value verification (FR-006)
    decide, and a found key that doesn't verify is reported, never adopted.
  - Keying the item by environment and library keeps development and TestFlight keys apart, and
    lets an old library's key sit unused (spec edge case).
- **Alternatives**: One item for "the" sync key: can't hold a new library's key while an old one
  exists, and makes a race loser overwrite the winner's key.

## R7: Account identity and environment

- **Decision**: The app reports the account as the CloudKit user record name
  (`CKContainer(identifier: "iCloud.com.kafkade.toku").userRecordID()`) and status from
  `accountStatus()`, re-checked on `CKAccountChanged`. The environment comes from an Info.plist
  value `TokuCloudKitEnvironment` set per build configuration (Debug: `development`;
  Release/TestFlight: `production`), matching the `com.apple.developer.icloud-container-environment`
  entitlement that #280 sets. The concrete CloudKit calls live in #275's transport; this feature
  defines the `ICloudAccountObserver` protocol, its fake, and how results map to events.
- **Rationale**: CloudKit clients should use account status and the user record id, not
  `NSUbiquityIdentityDidChange` / `ubiquityIdentityToken` (iCloud Drive)
  ([CKAccountStatus](https://developer.apple.com/documentation/cloudkit/ckaccountstatus),
  [ubiquityIdentityToken](https://developer.apple.com/documentation/foundation/filemanager/ubiquityidentitytoken)).
  `temporarilyUnavailable` means keep data and wait for `CKAccountChanged`. There's no runtime
  API for the CloudKit environment
  ([forum](https://developer.apple.com/forums/thread/707098)), so it's baked in. Whether the user
  record id differs between environments isn't documented, so the binding stores both.
- **Alternatives**: Hashing the Apple ID or using `ubiquityIdentityToken`: not for CloudKit, and
  privacy-sensitive.

## R8: Two devices creating at once, and interruptions

- **Decision**: Order per attempt: (1) persist `creating` with a new `attempt_id`, `library_id`,
  and check value; (2) `store_key`; (3) `create_remote` as an atomic create-if-absent (#275:
  a fixed record name in a custom zone, saved with the "if not exists" policy). On `exists`, the
  device lost: it deletes its own Keychain item and continues as a joiner of the winner. On
  `refresh` with an unfinished attempt, it looks at the remote first: its own library → continue;
  another → lost; none → `create_remote` again with the same id and key.
- **Rationale**: FR-005 and FR-014. Storing the key before publishing means a published library
  always has its key on at least one device; resuming the same attempt never makes a second
  library.
- **Alternatives**: Publishing first, then storing the key: a crash in between leaves a library
  nobody can read. Leader election through the Keychain: the Keychain has no atomic operation
  across devices.

## R9: Testing without the Apple Developer Program

- **Decision**:
  - **Rust**: transition unit tests (every row of the table in [data-model.md](data-model.md)),
    kit codec tests (round trip, exhaustive single errors and adjacent swaps for many random
    keys, lenient input, versions), check-value tests, and scenario tests in a simulated world
    (`toku-core` test module plus `toku-db` persistence): simultaneous creation, delayed
    Keychain delivery, wrong kit, sign-out/in, account switch (D4 B), sync off/on, library
    missing, and interruption after each step. A log/output scan test for SC-005.
  - **Swift (TokuKit)**: an `EnrollmentDriver` that executes actions through `SyncKeyStore`,
    `ICloudAccountObserver`, and `RemoteLibraryDirectory` protocols, tested with fakes on the
    macOS host (`swift test`); the real Keychain store compiles everywhere but is exercised only
    in signed builds.
  - **Owner checks on devices** (#297): real iCloud Keychain delivery, sign-out/in, TestFlight
    environment.
- **Rationale**: FR-019; CI has no signing identity, the ad-hoc Mac build has no Keychain access
  group, and calling CloudKit without entitlements may terminate the app (research pass), so real
  services must stay out of unsigned test builds.
- **Alternatives**: UI tests with the real Keychain on the simulator: unsigned simulator builds
  have no access group; results wouldn't reflect iCloud Keychain.

## R10: Rejoining after sync off, and the "populated" check

- **Decision**: "Holds books" means at least one non-deleted book. Turning sync off keeps the
  binding as "last bound"; turning on again joins the remote library only if it's the last bound
  one (then the populated check doesn't apply) or this library is empty. Edits made while sync was
  off reach the remote through #274's op log (op emission keeps running once a device identity
  exists); this feature only guarantees the binding is kept and verified.
- **Rationale**: FR-011 and FR-012 together: a device must be able to rejoin its own library with
  its books, while a different populated library is refused.
- **Alternatives**: Clearing the binding on sync off: the next turn-on would refuse the device's
  own library as "populated".

## Considered and not used

- `CKRecord.encryptedValues` (Apple-managed field encryption keyed from iCloud Keychain): ADR-017
  D-05 chose a client-encrypted whole-op envelope with a toku-owned key and a recovery kit
  independent of Apple; encrypted values also leave references and indexes in the clear.
- Password + Secret Key wrapping (ADR-013): explicitly deferred by ADR-017 D-06.
