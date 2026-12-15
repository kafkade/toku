# Contract: sync ops and backup rows

What this feature adds to the sync op fields and the canonical backup and snapshot rows, and what the previous build does with each change. `BACKUP_FORMAT_VERSION` stays 2, and `SYNC_PROTOCOL_VERSION` and `ENCRYPTION_ENVELOPE_VERSION` are unchanged (research R1).

## Sync op fields

| Op | New or changed fields | This build | Previous build |
| --- | --- | --- | --- |
| Book Create | `publisher` (string or null), `read_count` (integer or null) | Inserts them | Inserts the book without them (its insert names only known columns) |
| Book Update | `publisher`, `read_count`, `created_at` may appear | Writes them with per-field LWW (`metadata_provenance.sync_hlc`) | Skips unknown names (`BOOK_FIELDS` whitelist); the op applies |
| Session Create | `started_at` = the finish instant, `start_unknown: true` when the start isn't known | Stores `started_at = NULL` | Stores start = finish (a zero-length read); the op applies |
| Review Create | Unchanged shape: `book_id`, `content`, `rating` (null) | Inserts | Inserts (merge already exists) |
| Note Create | Unchanged shape: `book_id`, `content` | Inserts | Inserts (merge already exists) |

`start_unknown` is read only on Session Create. Session updates still change only `finished_at`, `rating`, and `notes`.

Enrollment backfill emits Create ops for live notes and reviews, in addition to the entities it covers today.

## Backup and snapshot rows (format 2, additive)

| Row | Field | Written | Read by this build | Read by the previous build |
| --- | --- | --- | --- | --- |
| `BookRow` | `publisher` | Value or omitted when null | Defaults to null | Ignored (no `deny_unknown_fields`) |
| `BookRow` | `read_count` | Value or omitted when null | Defaults to null | Ignored |
| `ReadingSessionRow` | `started_at` | Always a string: the start, or the finish instant when unknown | As written unless `start_unknown` | As written |
| `ReadingSessionRow` | `start_unknown` | `true` only when the start is unknown; otherwise omitted | `true` means store null; default `false` | Ignored, so start = finish |

Notes and reviews already have backup rows; imported ones need nothing new.

## Compatibility guarantees

- A backup made by this build restores on the previous build without error. Unknown starts come back as start = finish, and publisher and read count are dropped.
- A backup made by the previous build restores on this build unchanged.
- A device running the previous build applies every op this build emits; none of them fail or retry forever. Tests: see the plan's FR-015 and FR-017 rows.
