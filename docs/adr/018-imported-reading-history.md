# ADR-018: Imported Reading History — Unknown Starts and Date-Only Finishes

**Status**: Accepted
**Date**: 2026-12-14

## Context

Goodreads exports a book's latest read as a date only (`Date Read`, `YYYY/MM/DD`), with no start date and no time. Spec `specs/001-lossless-goodreads-import/` (issue #293) imports it as a finished reading session. Before this ADR, every session had a required start (`reading_sessions.started_at NOT NULL`) and an instant with a time of day.

The maintainer chose (spec decisions D2 and D8) to store an unknown start as unknown and to place date-only values at a fixed time of day. Both choices outlive this importer: other importers, backups, sync, statistics, and the app read the same sessions.

Constraints:

- Statistics group finishes by UTC year and month (`toku-core` `stats.rs`).
- An older build rejects a session without a start. Sync: `merge_session_create` returns an error, and the op retries on every sync. Backup: `ReadingSessionRow.started_at` is a required string. R-13's version-safe suspension (#278) isn't implemented yet.
- ADR-012: additive optional fields don't bump the backup format; a restore refuses newer formats.

## Decision

1. **An unknown start is stored as `NULL`.** `ReadingSession.started_at` becomes optional. Statistics that need a start (average days to finish, reading speed) skip such sessions; period counts already use the finish.
2. **Wire and backup encode an unknown start compatibly.** Session Create op fields and `ReadingSessionRow` keep `started_at` as a string set to the finish instant and add `start_unknown: true`. Builds that know the flag store `NULL`; older builds ignore it and keep a zero-length read. Formats stay at their current versions.
3. **Date-only values are 12:00 UTC on that date.** This keeps the calendar date the same from UTC−12 to UTC+11 and gives two devices importing the same file identical instants.
4. **Imported child rows have deterministic ids** derived from the book id and the item (SHA-256 as a version-8 UUID), so fill-only re-imports can recognize them after edits or deletion.
5. **Session deletion, if ever added, must leave a marker** that importers consult, so a deleted imported read isn't brought back.

## Consequences

- Positive: no invented start dates; yearly statistics match the source's calendar dates; previous builds keep syncing and restoring.
- Negative: a device on an older build shows imported reads as one-day reads until it updates. `start_unknown` must be kept until R-13 suspension ships and an explicit format version replaces it.
- Every reader of `started_at` (core, db, FFI JSON, Swift `ReadingSessionEntry`, dormant web views) must handle a missing start.
- Future importers (StoryGraph, Calibre) should use the same convention for date-only values.
