# ADR-006: Sync Strategy — Changeset-Based REST with Optional Encryption

**Status**: Superseded by ADR-010
**Date**: 2026-04-26
**Superseded by**: [ADR-010](010-self-host-auth.md) (2026-06-26) — the unauthenticated
relay model and optional encryption were replaced with a self-hosted server using mandatory
zero-knowledge E2E encryption and 1Password-style SRP authentication. See ADR-010 for the
rationale and the revised threat model.

**Original decision** (archived): Multi-device sync via a lightweight changeset-based REST
API with optional client-side symmetric encryption. Lighter than Pildora's zero-knowledge
model.

## Context

Toku must work fully offline on a single device. Sync is opt-in and additive. Users
want to sync between a desktop CLI, iOS app, and web app. Book data is personal but not
health-critical — it does not require the zero-knowledge architecture used in Pildora.

## Decision

- **Protocol**: Append-only changeset (op-log) synced via REST API.
- **Server**: Thin Axum service storing encrypted or plaintext changesets + sync cursors.
- **Encryption**: Optional client-side symmetric encryption using Argon2id (KDF) +
  AES-256-GCM. User sets a passphrase; server stores opaque blobs.
- **Web app**: Connected companion (server-backed), not full local-first. Native clients
  are authoritative.
- **Deployment**: Self-hosted Docker image first. Managed instance optional and deferred.

### Entity-specific merge rules

> **Amended (#284)**: the rules below were order-dependent. See
> [Amendment — order-independent merge](#amendment--2026-12-05-order-independent-merge-284),
> which is authoritative for books, sessions, progress, status, tags, and deletes.

| Entity | Strategy |
|--------|---------|
| Books (metadata) | Last-write-wins per field (HLC timestamp) |
| Reading sessions | Append-only (immutable facts, no conflicts) |
| Reading progress | Monotonic (highest page / latest timestamp wins) |
| Notes / Reviews | LWW with conflict detection (store both versions) |
| Deletes | Soft delete with 30-day tombstone retention |
| Cover images | Content-addressed, lazy-fetch (not in critical sync path) |

### What the server can vs. cannot see (with encryption enabled)

| Server CAN see | Server CANNOT see |
|----------------|------------------|
| Op count, timestamps | Book titles, authors, ISBNs |
| Device IDs | Ratings, reviews, notes |
| Entity types (book, session) | Reading progress, shelf names |

### Comparison to Pildora

| Aspect | Pildora | Toku |
|--------|---------|------|
| Encryption | Mandatory E2E, zero-knowledge | Optional symmetric |
| Key hierarchy | Master → Vault → Item | Single derived key |
| Auth | SRP (zero-knowledge) | Standard auth (or passphrase only) |
| Sharing | Encrypted vault sharing | None (personal tool) |
| Recovery | Recovery key + emergency access | Local SQLite is recovery |
| Engineering cost | ~3 months crypto work | ~2–3 weeks sync work |

## Rationale

- Book data is personal but a reading list leak is not a health crisis. Optional
  encryption is the right trade-off.
- A single passphrase → single key avoids the complexity of key hierarchies, SRP, and
  asymmetric wrapping.
- Entity-specific merge rules prevent the "one merge strategy for everything" trap.
- The web app as a connected companion avoids browser-SQLite complexity for a solo dev.

## Alternatives Considered

| Option | Rejected Because |
|--------|-----------------|
| cr-sqlite (CRDTs) | Experimental, unproven on iOS/WASM — kept as research branch |
| File-based sync (iCloud/Dropbox) | SQLite + cloud sync = corruption risk |
| Turso/libSQL | Mandatory cloud dependency conflicts with local-first |
| Full zero-knowledge (Pildora model) | 3x engineering effort for marginal privacy gain |

## Open Questions (to resolve before Phase 7)

- [ ] cr-sqlite maturity — re-evaluate as potential native-client optimization
- [ ] Snapshot compaction strategy for large op logs
- [ ] Device provisioning UX (first-time sync setup flow)
- [ ] Schema migration during sync (how do ops from different app versions coexist?)

## Amendment — 2026-12-05: Order-independent merge (#284)

> Every device that has received the same set of ops now holds the same library, whatever
> order the ops arrived in, however often, and across a crash mid-apply (ADR-017 D-11,
> `docs/release-alpha.md` R-11). This amendment replaces the merge rules above where they
> differ. Implementation: `crates/toku-db/src/merge.rs`, `sync_repo.rs`, `sync_state.rs`.

- **Ordering**: an op's version is its HLC, compared as (physical time, counter, device
  prefix), then its op id. HLC strings are never compared (the counter is zero-padded to a
  minimum width, so string order breaks past 9999). A device stamps each local op after every
  HLC it has seen (a stored watermark), so an edit made after seeing a change always wins.
- **Applying an op**: logging and materializing it is one transaction, done once per op id; a
  failure leaves neither, and the retry starts over. An op whose parent (book, reading,
  progress entry) hasn't arrived is kept and applied when the parent does. Local changes go
  through the same merge as remote ones.
- **Book fields**: last writer wins per field. Each update names, per field, the writes it
  replaces (`_base`); writes not replaced by anything are concurrent, and every value that
  lost to the current one is listed for review (identically on every device, and not until
  every replaced write it names has arrived). Resolving publishes an update that replaces the
  values the user was shown; a value that arrived since stays listed against the choice, and a
  choice made on a conflict that changed since it was shown does nothing.
- **Reading status**: last writer wins, like any field. The receiving device does not check the
  transition (it can't judge it out of order); the sender checked it against its own state.
- **Reading sessions**: never deleted. Finish date, rating, and note are last-writer-wins.
- **Reading progress**: a log of entries, not monotonic; the current position is the latest
  entry. Its link to a reading is last-writer-wins. Deleting an entry wins over every
  earlier or later write to it.
- **Tags**: matched by name ignoring ASCII case (`SciFi` = `scifi`; `É` ≠ `é`). A book's
  membership in a tag is last-writer-wins between add and remove; the spelling is the latest.
- **Deletes**: a delete leaves a tombstone, kept indefinitely (not 30 days), so a late
  create or update can't bring the entity back.
- **Relationships (#286)**: author links, identifiers, shelves, and shelf memberships keep the
  last write to each link (present or removed) and derive the visible rows from it. A book
  lists an author once per role and name. An ISBN or Goodreads id belongs to one book: of the
  books linking it, a live one before a deleted one, then the newest link. Shelves match by
  exact name; deleting a shelf hides its earlier memberships for good, so a shelf made again
  starts empty. Which op each write emits is in the
  [sync mutation matrix](../sync-mutation-matrix.md).
- **Not covered**: `updated_at` and per-device row ids (tags) are local bookkeeping. Libraries
  synced through the relay before this change must reseed (#212), since their ops carry no
  `_base`. Seeding a device (#274, #212) must install values, registers, revisions and bases,
  tombstones, waiting ops, and the watermark together.
