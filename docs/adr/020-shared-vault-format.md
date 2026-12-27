# ADR-020: Adopt the Shared kafkade Vault Format

**Status**: Accepted
**Date**: 2026-12-26
**Amends**: ADR-012 (backup encryption), ADR-016 (at-rest encryption), ADR-017 D-06 and D-07 (sync
key custody, recovery kit, opt-in encryption), ADR-019 (recovery kit v1, key check v1, Keychain
item)

## Context

[kafkade-core](https://github.com/kafkade/kafkade-core) holds the privacy design that every kafkade
app shares: the [design](https://github.com/kafkade/kafkade-core/blob/main/docs/design.md) and the
[vault format](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md), approved on
2026-12-25. Its roadmap lists the
[accepted toku decisions it reopens](https://github.com/kafkade/kafkade-core/blob/main/docs/roadmap.md#accepted-decisions-this-reopens):
ADR-016, ADR-017 and ADR-019 (opt-in encryption, recovery kit, key check) and ADR-012 (backups are
unencrypted unless a key is set). Each app approves those changes in its own repository.

Since 2026-12-25, toku has [paused](https://github.com/kafkade/kafkade-core/blob/main/docs/roadmap.md#paused)
building the parts that would be replaced: #274 (transport), #275 (iCloud sync) and #276
(encryption).

Of the shared code, only `kafkade-store`'s migration runner is built. toku uses it from `v0.1.0`.
Everything else below is a decision, not shipped behaviour.

## Decision

toku adopts the shared vault format with the **Standard** key policy
([two key policies](https://github.com/kafkade/kafkade-core/blob/main/docs/design.md#two-key-policies)).
The format lives in kafkade-core. toku links to it and doesn't copy it.

1. **Encryption at rest is always on.** There is no setting to turn it off, and no failure falls
   back to an unencrypted library
   ([Encryption is always on](https://github.com/kafkade/kafkade-core/blob/main/docs/design.md#encryption-is-always-on)).
   The database key is 32 random bytes, kept on this device only
   ([Keys](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#keys)).
2. **Opening is safe.** toku opens its library by the shared
   [safe opening](https://github.com/kafkade/kafkade-core/blob/main/docs/design.md#safe-opening)
   rules. The key check beside the database is a hint. No result of it creates, resets or replaces
   a library ([Local library](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#local-library)).
3. **One recovery code.** The recovery kit is replaced by the shared 30-character recovery code
   with a typo check (D2, [The code](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#the-code)).
4. **A second device brings the key itself.** By default the sync key isn't in iCloud Keychain. A
   new device scans or types the recovery code, or scans a
   [device QR code](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#device-qr-code)
   from a device that is already set up (D9, D10). The person can turn iCloud Keychain on, after
   the app explains what that means
   ([the key item](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#standard-the-key-item)).
   A key is used only after it opens the library's header, which replaces the `kc1` check value.
   A missing key still means "waiting for the key", never "new library".
5. **A normal backup is always encrypted.** It is an age file with a passphrase (scrypt, 256 MiB)
   around a restricted tar archive (D4, D6,
   [Backup file](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#backup-file)).
   This replaces ADR-012's ZIP container, its `encrypted` flag, and both of its keys (the sync key
   and the Argon2id backup passphrase). A backup never holds keys, recovery codes or sync
   progress. Restoring follows the shared
   [restoring](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#restoring)
   rules, in the app and the CLI alike. ADR-012 D3's merge-style `toku import backup` is dropped:
   there is one restore, and it replaces the library.
6. **An unencrypted copy is a separate choice.** JSON, CSV, Markdown and BibTeX exports stay.
   Each time, the app warns that anyone with the file can read it and asks to confirm. It never
   makes one automatically, on a schedule or by default, and never includes keys or codes.

### What toku keeps

- ADR-012: one canonical, lossless domain schema for the whole library (D1, D2), and covers left
  out of backups. The files inside the tar archive come from that schema.
- ADR-016: SQLCipher, with the key applied before anything else is read, and a wrong key failing
  cleanly, never a partial open.
- ADR-017: sync is opt-in and goes through the user's CloudKit private database (D-05). The
  database key and the sync key have separate lives, and the database key is never derived from
  the sync key (D-06). SQLCipher uses CommonCrypto on Apple (D-07). Asking for Face ID stays
  toku's choice.
- ADR-019: enrollment decisions are made in Rust, never in Swift, and a key crosses the FFI only
  as an opaque handle.
- Merge rules and app data stay in toku.

### When it lands

toku adopts the shared code in kafkade-core's phases: storage and keys in
[Phase 1](https://github.com/kafkade/kafkade-core/blob/main/docs/roadmap.md#phase-1-storage-and-keys),
after the pilots kora, rook and ldgr; backups in
[Phase 2](https://github.com/kafkade/kafkade-core/blob/main/docs/roadmap.md#phase-2-backups-and-deletion);
sync in [Phase 3](https://github.com/kafkade/kafkade-core/blob/main/docs/roadmap.md#phase-3-sync).
Issues #274, #275 and #276 stay paused until then. Each step that changes a saved format gets its own
spec.

## Consequences

- Positive: toku gets storage, keys, backups and sync once, shared with six other apps, instead of
  building and reviewing its own. A backup opens with ordinary `age` and `tar` tools.
- Positive: by default, someone who takes over the Apple account and its Keychain still needs the
  recovery code or a device to read synced data.
- Negative: a second device needs the recovery code or a device already set up, unless iCloud
  Keychain is on.
- Negative: storage, backup and sync milestones in `docs/release-alpha.md` now wait for
  kafkade-core's phases.
- Neutral: the recovery kit (`TKS1`), the check value (`kc1`) and the passphrase backup are
  replaced, not migrated. No real data exists yet.

## Approval

| Date | Decision |
| --- | --- |
| 2026-12-26 | Approved by the maintainer: "Go ahead and close Phase 0, making the necessary changes to the documentation in kora, fond, toku and kento" |

## References

- kafkade-core: [design](https://github.com/kafkade/kafkade-core/blob/main/docs/design.md),
  [vault format decisions](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#decisions),
  [what changes in each app](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#what-changes-in-each-app),
  [roadmap](https://github.com/kafkade/kafkade-core/blob/main/docs/roadmap.md)
- ADR-012, ADR-016, ADR-017, ADR-019
- Issues: #274, #275, #276
