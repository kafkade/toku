# Research: the common licence, then kafkade-core's migration runner

Checked on 2026-12-26. The runner's own research is in
[kafkade-core's research](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/research.md);
this covers only what toku needs to know.

> **Revised 2026-12-26**: the carry-over of `refinery`-made databases described here was removed on the maintainer's
> order, because no kafkade app has real-world data. Such a file is now refused unchanged; see
> [the plan's revision](plan.md#2026-12-26-the-carry-over-removed).

## R1. Which licences toku's dependencies use

- **Decision**: allow `AGPL-3.0-only` plus the 15 licences the shipped graph uses: `Apache-2.0`,
  `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `BSL-1.0`, `CC0-1.0`, `CDLA-Permissive-2.0`, `ISC`,
  `MIT`, `MIT-0`, `MPL-2.0`, `Unicode-3.0`, `Unlicense`, `Zlib` and `bzip2-1.0.6`. Add an exception for `sqlcipher-src`
  only, allowing `blessing` and `WTFPL` (spec D1).
- **Rationale**: `cargo deny list` on `toku-ffi` with `sqlcipher` for the three Apple targets, without dev-dependencies,
  found exactly these. A trial `check licenses` with that list refused only `sqlcipher-src` 419.0.6
  (`MIT AND BSD-3-Clause AND blessing AND WTFPL`). Every one allows the AGPL: the permissive ones by their terms;
  MPL-2.0 because neither `option-ext` nor `cbindgen` carries the "Incompatible With Secondary Licenses" notice in its
  source files; `blessing` is SQLite's public-domain dedication; the FSF lists `WTFPL` as GPL-compatible.
- **Alternatives considered**: a broad list of common licences (refused, because unused entries hide what toku actually
  depends on); `blessing` and `WTFPL` everywhere (spec D1, option B).

## R2. The licence check's configuration

- **Decision**: a `[licenses]` section in `deny.toml` with `allow`, `confidence-threshold = 0.8` (the default, written
  out) and `exceptions = [{ crate = "sqlcipher-src", allow = ["blessing", "WTFPL"] }]`. The gating command becomes
  `cargo deny --manifest-path crates/toku-ffi/Cargo.toml --locked check advisories licenses` (spec D2). The existing
  `[graph]` section already scopes it to what the app ships.
- **Rationale**: cargo-deny's [licence configuration](https://embarkstudios.github.io/cargo-deny/checks/licenses/cfg.html)
  denies anything not allowed, and `exceptions` limits a licence to named crates. Since 0.18.4 GNU licences match
  exactly, so `AGPL-3.0-only` must be listed as written. Verified on 2026-12-26 with cargo-deny 0.22.2, the version CI
  pins, in a throwaway copy with the workspace licence set to `AGPL-3.0-only`: `advisories ok, licenses ok`, with no
  unused-licence warning; without the exception it fails naming `sqlcipher-src`, `blessing` and `WTFPL`. cargo-deny
  0.22 has no `--config` option and reads `deny.toml` from the current directory, so CI runs it from the repository
  root, as it does today.
- **Alternatives considered**: a separate job (refused: a new job would have to join `Validate.needs`, its path filter
  map, and the required checks in `kafkade/github-infra`).

## R3. Material from elsewhere

- **Decision**: three items, each keeping its own terms.
  1. **Fonts** in `brand/fonts/`: IBM Plex and Space Grotesk under the SIL Open Font License 1.1, with their licence
     files alongside, already named in the brand guidelines. No change.
  2. **Open Library responses** in `crates/toku-meta/tests/fixtures/`, recorded from the API. Open Library's catalogue
     is public-domain data from libraries, and its contributions are CC0
     ([Open Library](https://openlibrary.org/help/faq/using)). One field is different: the author record's `bio`, a
     724-character passage that reads like Wikipedia's lead about Frank Herbert (not compared), so it may be under
     CC BY-SA. No code reads it. Remove the field (P2) and say in a short fixtures README where the files came from.
  3. **Goodreads export sample** in `crates/toku-import/tests/fixtures/goodreads/`: eight rows written for the tests,
     with real book facts (titles, authors, ISBNs) and made-up reading data. Facts carry no copyright. No change.
- **Rationale**: a search found no vendored code, no crypto test vectors, no Swift packages, no JavaScript or CSS
  libraries, and no copied source beyond one comment in toku's own test (`backup_container.rs:440`, copied from toku's
  earlier code).
- **Alternatives considered**: keeping the `bio` with a CC BY-SA attribution (refused: whether CC BY-SA 4.0 text may
  sit in an AGPL repository is unclear, and the field does nothing).

## R4. Who has to agree to relicensing

- **Decision**: no one beyond the maintainer.
- **Rationale**: `git log` shows only the maintainer, dependabot (version bumps in manifests and lockfiles, which carry
  no copyrightable work) and commits made with Copilot. Eight crates are on crates.io under MIT (core, db, import, meta
  and export at 0.4.0; sync-client, cli and web at 0.3.2); those releases stay MIT.

## R5. The SQLite library version and the advisory

- **Decision**: `rusqlite` 0.44.0 with the same features (`bundled`, `column_decltype`, and `bundled-sqlcipher` or
  `bundled-sqlcipher-vendored-openssl` through `toku-db`'s features). Remove the RUSTSEC-2026-0502 ignore from
  `deny.toml` and `.cargo/audit.toml`, and close #291.
- **Rationale**: rusqlite 0.44.0 needs `libsqlite3-sys` ^0.41.0, which pins `sqlcipher-src` =421.0.0 (SQLCipher 4.21.0);
  the advisory is patched from 420.0.0. The feature names are unchanged. rusqlite 0.44 needs Rust 1.89, and toku's
  `rust-version` is 1.92.
- **Breaking changes checked**: from the release notes for 0.42, 0.43 and 0.44. toku has no custom `ToSql` or `FromSql`
  (0.44 refactors `ToSql`), no virtual tables, no session extension, and doesn't use rusqlite's `chrono` feature (0.44
  deprecates it). 0.43 refuses empty or comment-only SQL; no migration file is comment-only. The compiler and the test
  suites confirm the rest.
- **SQLCipher file format**: 4.19 to 4.21 stay within SQLCipher 4's default format, so encrypted libraries open
  unchanged. `crates/toku-db`'s `sqlcipher-vendored-openssl` tests and the XCFramework's FFI smoke test cover it.

## R6. Carrying over and the runner's `adopt`

- **Decision**: toku begins an immediate transaction, checks the state again, checks that the history belongs to this
  set, calls `adopt` at its highest step, drops that table, and commits. This needs `adopt` to work inside a
  transaction the caller already holds (P1). If the state read under the lock is already marked, another opener
  carried it over first, and toku goes on to `migrate`. Any error rolls the transaction back explicitly.
- **The history must belong to this set** (found in review): both the library and the relay kept
  `refinery_schema_history`, and both start with a step 1 called `initial_schema`. Without a check, a relay at step 10
  opened as a library would be adopted at step 10, lose its history, then fail at step 11, leaving a damaged file. So
  the carry-over and the library check share one predicate, a "legacy history for this set"
  ([data model](data-model.md#a-librarys-state-on-open)): the set's own first tables (`books` for the library;
  `libraries` and `ops` for the relay), rows for exactly steps 1 to k, and names matching the set's wherever the set
  has the step. The tables matter at step 1, where both sets' step is called `initial_schema`. Anything else is
  refused before any write.
- **Nothing is written before a refusal** (found in review): `Database::open*` and `SyncDatabase::open` set
  `journal_mode=WAL` before migrating, which writes to the file and creates `-wal` and `-shm` files. The order becomes:
  apply the key (encrypted only), turn foreign keys on, read the runner's progress and refuse if it refuses, carry over
  if needed, `migrate`, and only then set WAL, so a refusal from `migrate` itself (another opener may have claimed an
  empty file for the other set) also comes before any write. Foreign keys stay on before every step, as the V26 rebuild needs. A file
  already in WAL mode can still be checkpointed by SQLite when the refusing connection closes; that changes no
  contents, so the guarantee for refused files is about schema, rows and header fields, and identical bytes only for
  rollback-journal files ([data model](data-model.md#a-librarys-state-on-open)).
- **Rationale**: the contract says to adopt and drop "in one transaction", but the runner contract's `adopt` takes
  `&mut Connection`. With rusqlite, a `Transaction` only lends `&Connection`, and if `adopt` opens its own transaction
  with `BEGIN`, SQLite refuses it inside the caller's. A savepoint nests inside a caller's transaction, and works alone
  too.
- **What an older build does with a carried-over library**: refinery 0.10.1 first runs
  `CREATE TABLE IF NOT EXISTS refinery_schema_history` outside a transaction, sees no applied steps, then runs step 1,
  which fails because `books` exists (V1 has no `IF NOT EXISTS`), and rolls step 1 back. The library keeps its data
  and marks, plus an empty history table. The new build ignores it: the library is marked, so no carry-over runs.
  Verified in `refinery-core` 0.10.1 `src/traits/sync.rs` (`get_unapplied_migrations`, `migrate`).
- **Alternatives considered**: adopt first, then drop the table in a second transaction, and drop any leftover history
  on later opens (P1, option B).

## R7. The library check

- **Decision**: `inspect_library` reads the runner's `progress` on its read-only connection. If the runner reports
  "unmarked, not empty", it falls back to `refinery_schema_history`, as today, until the carry-over code goes. The JSON
  the FFI returns keeps its fields and meaning ([contract](contracts/library-inspection.md)).
- **Rationale**: the Mac app's `LegacyLibraryMigrator` (R-14) inspects the unsandboxed beta's library, which `refinery`
  made, before copying it in, and checks afterwards that `schema_version == current_schema_version`. Both still need
  to hold.

## R8. How tests reach the sets

- **Decision**: `toku-db` exports `LIBRARY_MIGRATIONS` and `toku-sync` exports `SYNC_SERVER_MIGRATIONS`, each a
  `kafkade_store::MigrationSet`. `current_schema_version()` becomes the set's last step.
- **Rationale**: `tests/migration_v26.rs` embeds the migrations itself today because `migration_runner()` is
  `pub(crate)`. With one exported set, the tests, the fingerprint test and the carry-over tests use exactly what the app
  runs.

## R9. Where toku-sync's tests run

- **Decision**: locally, as today (P3). CI only type-checks `toku-sync` (`cargo check -p toku-sync` in the non-gating
  job).
- **Rationale**: the relay is dormant and toku is paused; its migrations shouldn't change while it is.

## R10. Encrypting and decrypting a library (found in review)

- **Decision**: `crypt_migrate::encrypt_to` and `decrypt_to` copy `user_version` and `application_id` from the source
  to the attached target, in the same statement batch as `sqlcipher_export`, before detaching. Before it swaps the
  files, the CLI compares the two files' header fields, and their highest `refinery_schema_history` step when there is
  one, read directly; the runner's `progress` would refuse an unmarked legacy source.
- **Rationale**: SQLite's `VACUUM` (and so `VACUUM INTO`, which `compact_copy` uses) keeps both header fields, but
  SQLCipher's `sqlcipher_export` copies only tables and data (`sqlcipher_exportFunc` in `sqlcipher-src` 419.0.6 has no
  header copy, unlike `sqlite3RunVacuum`'s `aCopy`). Today the `refinery` history is a table, so it survives. After the
  change, an encrypted or decrypted copy would be "unmarked, not empty" with no history, and the next open would refuse
  it. Only the CLI developer tool calls these functions (`crates/toku-cli/src/main.rs:1432`, `:1530`); the FFI doesn't.

## R11. Backups and older builds (found in review)

- **Decision**: no change to backups; the changelog says that a library opened by the new build can't be opened by an
  earlier one, and that backups still move both ways.
- **Rationale**: a `.tokubackup` holds logical rows and its own format version, and restore builds a fresh library with
  the receiving build (`crates/toku-export/src/backup.rs`, `crates/toku-export/src/restore.rs`). Nothing in exports or
  sync snapshots records the SQLite step. A raw library, though, loses `refinery`'s history when carried over, so an
  earlier build fails on it at step 1 ([R6](#r6-carrying-over-and-the-runners-adopt)). `AGENTS.md` asks release notes to
  call out persisted changes older builds can't read.

## R12. Legal notices inside the app (found by comparing with fond)

- **Finding**: AGPL-3.0 §5(d) asks an interactive program to show "Appropriate Legal Notices", and §6 asks whoever
  conveys object code to say where the corresponding source is. fond found the same and opened kafkade/fond#270 for an
  About section. Two things differ in weight:
  - kafkade holds the copyright to toku, so the AGPL's conditions bind people who change and pass on toku, not
    kafkade's own builds. Showing the notices is still the practice the licence expects, and the shared wording should
    come from kafkade-core.
  - The MIT, BSD and Apache dependencies the app ships require their copyright and licence notices to travel with any
    binary distribution. toku shows none today; that is already true under MIT, and cargo-deny doesn't produce them.
- **Today**: builds go only to the owner's devices, through TestFlight (#280), so nothing is distributed to anyone
  else yet. toku's About screen (N-10, `toku-apple/App/Shared/PrivacyStatement.swift`) shows only the privacy promise.
- **Decision**: planning decision P4. This is general information, not legal advice.

## R13. Other licence statements (found in review)

- `crates/toku-sync/Dockerfile:67` labels the relay image `org.opencontainers.image.licenses="MIT"`; it becomes
  `AGPL-3.0-only` in the licence pull request.
- `.specify/presets/kafkade/preset.yml:14` says `MIT`: that is agentkit's own licence for its preset, generated from
  agentkit, not a statement about toku. It stays.
- The names policy names the bundle identifier `com.kafkade.toku` (`toku-apple/project.yml:50`), as fond's does for
  its own.
- No other MIT statement was found in crate READMEs, Swift package manifests, Info.plist files or GitHub templates.
