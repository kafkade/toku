# ADR-019: Sync Key Enrollment — Recovery Kit v1, Key Check, and an Effects-Based State Machine

**Status**: Accepted
**Date**: 2026-12-21
**Amended by**: [ADR-020](020-shared-vault-format.md) (2026-12-26): decisions 1, 2 and 5 follow
the shared kafkade vault format

## Amendment — 2026-12-26: Shared vault format (ADR-020)

> Approved by the maintainer on 2026-12-26. Where this ADR differs, ADR-020 wins. toku adopts
> this in kafkade-core's Phase 1 (keys and recovery) and Phase 3 (sync).
>
> - **Kept:** enrollment decisions are made in Rust and executed by Swift, which never decides
>   whether to create a library (3); the key crosses the FFI only as an opaque handle (4); a
>   missing key means "waiting for the key", never "new library".
> - **Changed (1):** the recovery kit `TKS1` becomes the shared 30-character
>   [recovery code](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#the-code)
>   with a typo check (D2 of the
>   [vault format](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#decisions)).
>   A second device can also scan a
>   [device QR code](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#device-qr-code)
>   from a device already set up (D10).
> - **Changed (2):** the `kc1` check value is replaced. A key is used only after it opens the library's
>   header, and the local key check follows the shared
>   [Local library](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#local-library)
>   rules: a hint, never a reason to create, reset or replace a library.
> - **Changed (5):** the Keychain item follows the shared
>   [key item](https://github.com/kafkade/kafkade-core/blob/main/docs/vault-format.md#standard-the-key-item).
>   It stays on the device by default; it goes into iCloud Keychain only if the person turns
>   that on (D9).

## Context

ADR-017 D-05 and D-06 decided that iPhone ↔ Mac sync uses a random sync key kept in iCloud
Keychain and backed up by a versioned recovery kit, and that enrollment is an explicit state
machine in which a missing Keychain item never means "new library". Spec
`specs/002-sync-key-enrollment/` (issue #273, accepted 2026-12-21 with D1 A, D2 A, D3 A, D4 B,
D5 A) turns that into requirements. Three choices outlive the issue: the kit's written format
(it's printed and kept for years), how a device proves a key belongs to a library, and where
enrollment decisions are made.

Constraints:

- The kit must catch every single-character typo and adjacent swap (SC-003); today's `TK-`
  Secret Key checksum is a truncated hash that misses about 1 in 1,024.
- iCloud Keychain delivery between devices has no bound and no notification; signing out can
  keep or merge Keychain items, so the Keychain can't separate accounts or libraries.
- Decisions belong in the Rust core (N-03); Keychain and CloudKit live in Swift (D-05); CI can't
  use real iCloud services.

## Decision

1. **Recovery kit code v1**: `TKS1-` + the 256-bit key in 52 base32 characters + two check
   characters from a linear code over GF(32) (`x⁵ + x² + 1`; `c1 = ⊕sᵢ`, `c2 = ⊕αⁱsᵢ`). The
   version digit is part of the code; a decoder refuses versions it doesn't know. The document
   shows the library's short id and date; it never shows an account, server, or Apple ID. Shown
   once, until the reader confirms keeping it.
2. **Key check value v1**: `kc1.` + AES-256-GCM seal of a constant under the sync key, with the
   library id in the associated data. Published with the remote library and stored locally;
   every key from the Keychain or a kit is verified against it before use.
3. **Enrollment is a pure state machine in `toku-core`** that returns actions (check the account,
   look at the remote, read/store/delete a Keychain item, create the remote library, show the
   kit, start/stop sync) and consumes their results as events. Swift executes actions through
   protocols with fakes; it never decides whether to create a library. State is persisted per
   library database, bound to library id + iCloud account + CloudKit environment.
4. **The key crosses the FFI only as an opaque handle**, with one export function for writing the
   Keychain item.
5. **One Keychain item per (environment, library)**, synchronizable, keyed
   `<environment>:<library_id>`.

## Consequences

- Positive: every enrollment scenario is testable in Rust on all CI platforms; the kit format is
  verifiable and versioned; a wrong or merged Keychain item can't be adopted silently.
- Negative: the kit is about 58 characters to type; a QR code (spec D1 C) is a possible follow-up.
  The remote directory must offer an atomic create-if-absent (#275). Swift can't zero its copy of
  the key bytes reliably during the Keychain write.
- A later password-wrapped key (ADR-013) or key rotation needs a kit v2 and check value v2; v1
  readers refuse them as "made by a newer toku".
