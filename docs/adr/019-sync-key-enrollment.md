# ADR-019: Sync Key Enrollment — Recovery Kit v1, Key Check, and an Effects-Based State Machine

**Status**: Accepted
**Date**: 2026-12-21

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
