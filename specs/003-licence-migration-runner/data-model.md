# Data model: the common licence, then kafkade-core's migration runner

The runner's own model (the file header's `application_id` and `user_version`, and the states it refuses) is in
[kafkade-core's data model](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/data-model.md).
This covers toku's side.

> **Revised 2026-12-26**: the carry-over of `refinery`-made databases described here was removed on the maintainer's
> order, because no kafkade app has real-world data. Such a file is now refused unchanged; see
> [the plan's revision](plan.md#2026-12-26-the-carry-over-removed).

## Migration sets

| Set name | Steps | Files | Exported as | Used by |
| --- | --- | --- | --- | --- |
| `toku-library` | 1 to 27 | `crates/toku-db/migrations/V1__…` to `V27__…` | `toku_db::LIBRARY_MIGRATIONS` | every `Database::open*` that migrates, the library check, `toku-db` tests |
| `toku-sync-server` | 1 to 10 | `crates/toku-sync/migrations/V1__…` to `V10__…` | `toku_sync::SYNC_SERVER_MIGRATIONS` | `SyncDatabase::open`, `toku-sync` tests |

Rules:

- Each entry is `Migration { step, name, sql: include_str!(…) }`, in step order. `step` is `refinery`'s `V` number and
  `name` is the file name's part after `__`, such as `initial_schema`.
- The set names never change. Renaming one would make every existing file "another set's".
- The SQL files don't change. Adding step 28 later means a new file and a new entry, and a new fingerprint.

## Fingerprint list (kafkade-core D2)

One committed constant per set, in its test file:

| Field | Type | Rule |
| --- | --- | --- |
| step | `u32` | One entry for every released step, 1 to the last, in order |
| fingerprint | `u64` | `MigrationSet::fingerprints()` for that step when it was released |

The test compares the whole list with `fingerprints()`. A missing, extra or different entry fails and names the step.
A new step is added to the list in the same change that adds the step.

## A library's state on open

Every open that migrates does this, in order: apply the key (encrypted libraries only), turn foreign keys on (and,
for the relay, set `busy_timeout`; both are connection settings, not writes), read the runner's `progress`, carry over
if needed, `migrate`, and only after it succeeds, set `journal_mode=WAL`. So no refusal, whether from `progress`, the
carry-over or `migrate`, follows a write by toku. The whole sequence waits up to 5 seconds for
another opener's lock (unless the connection already has a wait), and the carry-over's first check
reads in one snapshot, so concurrent first opens of the same library all succeed.

**What "unchanged" means for a refused file**: its schema, rows and header fields (`user_version`, `application_id`)
are as they were. For a file in rollback-journal mode with no `-wal`, its bytes are identical and no `-wal` or `-shm`
appears. A file that is already in WAL mode may have its pending WAL checkpointed into the main file when the
connection closes; that is SQLite's own recovery, which any reader does, and changes no contents.

A **legacy history for this set** is one predicate, used by the carry-over and by the library check alike: the file
has the set's own first tables (`books` for `toku-library`; `libraries` and `ops` for `toku-sync-server`), and
`refinery_schema_history` has rows for exactly steps 1 to k (no gaps, no repeats, k ≥ 1), with each row's `name`
equal to the set's name for that step wherever the set has the step. It is **in range** when k is at most the set's
last step, and **ahead** when k is past it. The tables check is what tells the two sets apart at step 1, where both
steps are called `initial_schema`.

| Runner says | `refinery_schema_history` | What toku does |
| --- | --- | --- |
| Empty | absent | `migrate`: marks it `toku-library`, applies steps 1 to 27 |
| At step k of 27 (k ≤ 27) | any | `migrate`: applies steps k+1 to 27, or nothing. An empty history left by an older build is ignored |
| Unmarked, not empty | legacy history for this set, in range (k ≤ 27) | **Carry over**: `BEGIN IMMEDIATE`; read the state again (if it is now marked, another opener did it: commit and go on); check the history again; `adopt(k)`; `DROP TABLE refinery_schema_history`; `COMMIT`. Any error: `ROLLBACK`. Then `migrate` |
| Unmarked, not empty | legacy history for this set, ahead (k > 27) | Refuse: made by a newer build. Nothing changes |
| Unmarked, not empty | anything that isn't a legacy history for this set: empty, absent, gapped, wrong names, or missing the set's tables (such as the relay's file opened as a library) | Refuse: not this set's file. Nothing changes |
| Ahead, another set, unmarked numbered, read-only | any | Refuse, as the runner does. Nothing changes |

The same table holds for `toku-sync-server` with 10 steps. The carry-over code is marked temporary and is removed once
no test library from before the change can exist.

## Encrypting and decrypting a copy

`crypt_migrate::encrypt_to` and `decrypt_to` copy the source's `user_version` and `application_id` to the target with
`PRAGMA toku_target.user_version = …` and `PRAGMA toku_target.application_id = …` after `sqlcipher_export`, before
detaching ([research R10](research.md#r10-encrypting-and-decrypting-a-library-found-in-review)). A source still
carrying `refinery`'s history (unmarked) copies it as a table, as today, and is carried over on its next open.

Before swapping files, the CLI reads both header fields directly (`PRAGMA user_version`, `PRAGMA application_id`) from
the source and from the copy, each on a correctly keyed connection that doesn't migrate, and requires them to be
equal, along with the highest `refinery_schema_history` step when the source has that table. It doesn't use the
runner's `progress` for this, because `progress` refuses an unmarked legacy file.

## Errors

| Today | After |
| --- | --- |
| `DbError::Migration(#[from] refinery::Error)` | `DbError::Migration(#[from] kafkade_store::StoreError)`, with the same `migration error: …` message prefix |
| `SyncError::Migration(String)` from `refinery::Error` | `SyncError::Migration(String)` from `StoreError`, unchanged otherwise |
| — | A carry-over refusal (a history past the last step, or one that isn't this set's) is `DbError::LegacyHistory { set, found }` (shown as `migration error: migration set toku-library: …`; `DbError::Migration` holds the runner's own `StoreError`) / `SyncError::Migration` naming the set and the step found, never contents |

The FFI keeps mapping `DbError` as it does today; no new error code crosses it.

## The library check's reading

`LibraryInspection` keeps its fields ([contract](contracts/library-inspection.md)). How each is found:

| Field | Runner says At step k | Runner says Ahead (found f) | Unmarked, not empty, with a legacy history for this set at k (in range or ahead) | Anything else (empty, another set, unmarked numbered, not a legacy history for this set) |
| --- | --- | --- | --- | --- |
| `is_toku_library` | `books` exists | `books` exists | true | false |
| `schema_version` | k | f | k | none |
| `current_schema_version` | 27 | 27 | 27 | 27 |

The reading never writes: inside one read transaction (`BEGIN` … `COMMIT` on the read-only connection), it calls
`progress` and, only for "unmarked, not empty", reads the history with a `SELECT`, so a carry-over by another
connection can't fall between the two reads. None of these states is an FFI error; only an unreadable file is, as
today.

## Licence allow-list (`deny.toml`)

| Entry | Value |
| --- | --- |
| `[licenses] allow` | `AGPL-3.0-only` and the 15 licences in [research R1](research.md#r1-which-licences-tokus-dependencies-use) |
| `[licenses] exceptions` | `sqlcipher-src`: `blessing`, `WTFPL` (spec D1) |
| `[sources]` (User Story 2) | `unknown-registry = "deny"`, `unknown-git = "deny"`, `required-git-spec = "tag"`, `allow-git = ["https://github.com/kafkade/kafkade-core"]`, as kafkade-core's [conventions](https://github.com/kafkade/kafkade-core/blob/main/docs/conventions.md#using-a-release-in-an-app) show |
| `[advisories] ignore` | RUSTSEC-2026-0502 removed in User Story 2 |
