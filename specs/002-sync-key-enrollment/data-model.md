# Data model: Sync key, recovery kit, and enrollment

Spec: [spec.md](spec.md) (accepted 2026-12-21; D1 A, D2 A, D3 A, D4 B, D5 A). Research references
(R1…R10) point to [research.md](research.md).

## Entities

### Sync key

- 32 random bytes from the OS CSPRNG (`getrandom`); `toku_core::crypto::SyncKey` (existing type,
  zeroized on drop, redacted `Debug`) gains `SyncKey::generate()` (R2).
- Lives in exactly two places: the iCloud Keychain item (see [Keychain item](#keychain-item))
  and the recovery kit the reader keeps. In process memory it sits behind an opaque FFI handle
  (`TokuSyncKey`), like `TokuBackupKey` (R5).
- Never in the library database, `config.toml`, backups, exports, logs, or error strings
  (FR-015).
- Independent of the at-rest database key (FR-016): never derived from, wrapping, or wrapped by
  it.

### Library identity

- A random UUID v4, created when sync is first turned on for a new library or adopted from the
  remote when joining (D5 A). Non-secret.
- Shown on the recovery kit document (not inside the typed code; FR-007).
- Rendered on the kit as the first 8 base32 characters of its bytes plus the creation date, so
  two kits can be told apart; the full UUID is stored and compared.

### Library check value

- Versioned, non-secret, published with the remote library (by #275's transport) and stored
  locally in the enrollment row.
- v1: `"kc1." + base64(nonce ‖ AES-256-GCM(sync key, plaintext = "toku-sync-key-check-v1",
  aad = "kind=sync-key-check,v=1,library=<uuid>"))` (R3). Verifying opens the seal; a wrong key
  or a different library id fails authentication. Reveals nothing about the key.
- An unknown prefix (`kc2.`, …) means "made by a newer toku" and is reported as such, never as
  "wrong key".

### Recovery kit

- **Code** (what the reader types; D1 A): `TKS1-` + 52 base32 characters (the 256-bit key,
  RFC 4648 alphabet, no padding) + 2 base32 check characters, grouped in fives for reading
  (layout in [contracts/recovery-kit-format.md](contracts/recovery-kit-format.md); R1). 58
  characters plus separators.
  - `TKS` = toku sync key; `1` = format version. Other versions are rejected as "made by a newer
    toku" (FR-007).
  - Check characters: a two-symbol code over GF(32) (`x⁵ + x² + 1`) over the 52 key symbols —
    `c1 = Σ sᵢ`, `c2 = Σ αⁱ·sᵢ` — which detects every single-character error and every
    swap of two adjacent characters (R1; verified exhaustively in tests).
  - Parsing ignores spaces and dashes, accepts lowercase, and maps `0→O`, `1→I`, `8→B` (characters
    outside the alphabet that are unambiguous look-alikes); anything else is a typo error that
    names the 5-character group it's in.
- **Document**: the code, the library's short identity, the creation date, and the instructions
  and warning (no server, no Apple escrow; anyone with the code and access to the iCloud data can
  read the library). Rendered as plain text and print-ready HTML in Rust (a successor to
  `EmergencyKit` that doesn't mention a server or an account email); the app shows, shares, and
  prints it.
- Shown once, at creation, until the reader confirms they kept it (D2 A, D3 A); never rendered
  again afterwards. The confirmation is recorded in the enrollment row.

### Enrollment binding

- `library_id` (UUID), `account_id` (opaque string from the app: the CloudKit user record name;
  R7), `environment` (`development` or `production`; R7).
- The key, pending outgoing changes, and sync position belong to one binding (FR-009). A device
  observing a different account or environment pauses.

### Enrollment state

One row per library database, in a new table (migration `V27__sync_enrollment.sql`):

| Column | Type | Meaning |
| --- | --- | --- |
| `id` | INTEGER PRIMARY KEY CHECK (id = 1) | Single row |
| `state` | TEXT NOT NULL CHECK (state IN (…states below…)) | Current state |
| `library_id` | TEXT | Bound library, when there is one |
| `account_id` | TEXT | Bound account, when there is one |
| `environment` | TEXT CHECK (environment IN ('development', 'production')) | Bound environment |
| `check_value` | TEXT | The bound library's check value (to verify keys offline) |
| `attempt_id` | TEXT | A creation attempt in progress (`creating`) |
| `kit_confirmed_at` | TEXT | When the reader confirmed keeping the kit (D3 A) |
| `pause_reason` | TEXT CHECK (pause_reason IN ('account_unavailable', 'account_changed', 'library_missing')) | Why `paused` |
| `observed_account_id` | TEXT | The other account seen, when `account_changed` |
| `updated_at` | TEXT NOT NULL | Last transition |

- Absent row = `off` with no history (every existing library after the migration; R-01).
- Not part of backups or exports (the canonical backup lists its tables explicitly and this one
  isn't added); what a restore does to enrollment is #287's decision.
- Written only through the state machine's `apply` in one transaction per transition.

## State machine

States: `off`, `checking`, `creating`, `awaiting_kit_confirmation`, `enrolled`,
`awaiting_key`, `join_refused`, `paused`. (`paused` carries `pause_reason`.)

Events come from the app (what it observed or what the reader did); each transition returns the
new state, the **actions** the app must perform next, and the reason and **user actions** the
UI may offer (FR-018). The full JSON shapes are in
[contracts/enrollment-ffi.md](contracts/enrollment-ffi.md).

### Events

| Event | From the app | Payload |
| --- | --- | --- |
| `turn_on` | Reader turns sync on | — |
| `account` | Result of `check_account` | `available(account_id)`, `no_account`, `restricted`, `temporarily_unavailable` |
| `remote` | Result of `look_remote` | `none`, `library(library_id, check_value)`, `failed` |
| `keychain` | Result of `lookup_key` | `found` (key handed to the core), `not_found`, `failed` |
| `key_stored` | Result of `store_key` | `ok`, `failed` |
| `created` | Result of `create_remote` | `created`, `exists(library_id, check_value)`, `failed` |
| `kit_entered` | Reader typed a kit | the code |
| `kit_confirmed` | Reader confirmed keeping the kit | — |
| `start_new_library` | Reader chose it (library missing, or D4 B on another account) | — |
| `turn_off` | Reader turned sync off | — |
| `refresh` | Launch, foreground, account-change notification | — |

### Actions (core → app)

`check_account`, `look_remote`, `lookup_key(library_id)`, `store_key(library_id)` (the app
exports the handle's bytes into the Keychain item), `create_remote(library_id, check_value)`
(atomic create-if-absent; #275), `delete_key(library_id)` (discard a losing attempt's key),
`show_kit`, `start_sync` / `stop_sync` (handed to #274/#275).

### Transitions

| From | Event | Condition | To | Actions |
| --- | --- | --- | --- | --- |
| `off` | `turn_on` | — | `checking` | `check_account` |
| `enrolled`/`awaiting_key`/`paused` | `account` `no_account` / `restricted` / `temporarily_unavailable` | — | `paused` (`account_unavailable`) | `stop_sync` |
| `enrolled`/`awaiting_key`/`paused` | `account` `available(a)` | bound to another account `b ≠ a`, or another environment (FR-009) | `paused` (`account_changed`, observed `a`) | `stop_sync` |
| `checking`/`paused`(unavailable, same account) | `account` `available(a)` | — | unchanged | `look_remote` |
| `checking` | `remote` `failed` | — | unchanged (FR-003) | none; reason "can't reach iCloud" |
| `checking` | `remote` `none` | — | `creating` (new `library_id`, new key, `attempt_id`) | `store_key` |
| `creating` | `key_stored` `ok` | — | `creating` | `create_remote` |
| `creating` | `created` `created` | — | `awaiting_kit_confirmation` | `show_kit` |
| `creating` | `created` `exists(L, cv)` | lost the race (FR-005) | `awaiting_key` for `L` (or `join_refused` if this library holds books) | `delete_key(own)`, `lookup_key(L)` |
| `creating` | `key_stored`/`created` `failed` | — | `creating` (retried on `refresh`) | none; reason shown |
| `awaiting_kit_confirmation` | `kit_confirmed` | — | `enrolled` | `start_sync` |
| `checking` | `remote` `library(L, cv)` | this library holds books and wasn't last bound to `L` | `join_refused` | none (FR-012) |
| `checking` | `remote` `library(L, cv)` | empty, or last bound to `L` (rejoin; FR-011) | `awaiting_key` for `L` | `lookup_key(L)` |
| `awaiting_key` | `keychain` `found` | verifies against `cv` | `enrolled` | `start_sync` |
| `awaiting_key` | `keychain` `found` | fails to verify | `awaiting_key` | none; reason "the key in iCloud Keychain belongs to another library" |
| `awaiting_key` | `keychain` `not_found` | — | `awaiting_key` | none; user actions: enter kit, turn off |
| `awaiting_key` | `kit_entered` | decodes and verifies | `enrolled` | `store_key(L)`, `start_sync` |
| `awaiting_key` | `kit_entered` | typo / newer version / wrong library | `awaiting_key` | none; specific reason (FR-006, FR-007) |
| `enrolled` | `remote` `none` | — | `paused` (`library_missing`) | `stop_sync` (FR-013) |
| `paused` (`library_missing` / `account_changed`) | `start_new_library` | — | `checking` (binding cleared, key discarded); creates only after `remote` `none` | `check_account` (FR-013, D4 B) |
| `enrolled`/`awaiting_key`/`paused` | `account` `available(b)` | `b` and the environment match the binding | unchanged | `look_remote` |
| `awaiting_key`/`paused` | `remote` `library(L, cv)` | `L` = bound library | `awaiting_key` (rejoin), or `creating` with `lookup_key(L)` when this device created `L` and the kit isn't confirmed | `lookup_key(L)` |
| `enrolled`/`awaiting_key`/`paused` | `remote` `none` or another library | (`awaiting_key`: another library is joined instead; `paused`: an unpublished creation resumes) | `paused` (`library_missing`) | `stop_sync` (FR-013) |
| `join_refused` | `refresh` | — | `checking` | `check_account` |
| any but `off` | `turn_off` | — | `off` (binding and `attempt_id` kept as "last bound") | `stop_sync` (key kept; FR-011) |
| `creating` | `refresh` | interrupted attempt | `creating` (same `attempt_id`) | `look_remote`, then continue: own id → `awaiting_kit_confirmation`; other id → lost race; none → `create_remote` (FR-014) |
| `awaiting_kit_confirmation` | `refresh` | relaunched before confirming | unchanged | `lookup_key(L)`, `show_kit` (the kit stays available until confirmed; D2 A, D3 A) |
| `enrolled`, `awaiting_key`, `paused` | `refresh` | — | unchanged | `check_account`, then `look_remote`, then `lookup_key` when awaiting |

Invariants (asserted in tests):

1. A library is created only after `remote` `none` from a completed look in the same attempt
   (FR-003); `failed` never leads to `creating`.
2. `store_key` happens before `create_remote`, so a published library always has its key
   somewhere (FR-014).
3. Any key adopted from the Keychain or a kit verified against the library's check value
   (FR-006).
4. Nothing is sent while not `enrolled`; `stop_sync` on every exit from `enrolled`.
5. No transition deletes local library data; `delete_key` only removes the losing attempt's own
   key.

## Keychain item

| Attribute | Value |
| --- | --- |
| Class | `kSecClassGenericPassword` |
| Service | `com.kafkade.toku.sync-key` |
| Account | `<environment>:<library_id>` |
| Access group | `$(AppIdentifierPrefix)com.kafkade.toku` |
| Synchronizable | `true` |
| Accessible | `kSecAttrAccessibleAfterFirstUnlock` (R6) |
| Data | the 32 key bytes |
| Label | `toku sync key` (no library title or account) |

Details and the behaviors this relies on are in R6.
