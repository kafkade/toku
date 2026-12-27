# Feature Specification: The common licence, then kafkade-core's migration runner

**Feature Branch**: `003-licence-migration-runner` (a name only; the maintainer creates branches)

**Created**: 2026-12-26

**Status**: Implemented

**Revised 2026-12-26**: the carry-over of `refinery`-made databases (kafkade-core D3, FR-014, FR-015's reading of
`refinery`'s history, FR-018's carry-over tests, User Story 2's scenarios 2 and 3, and the carry-over edge cases) was
removed on the maintainer's order, because no kafkade app has any real-world data and nothing needs carrying over. A
library or sync-server database an earlier build made with `refinery` is now unmarked and not empty, so the runner
refuses it, unchanged, like any other file that isn't the set's; the library check reports it as not a toku library.
The text below is left as accepted; [the plan's revision](plan.md#2026-12-26-the-carry-over-removed) records the
change.

**Input**: User description: "Move toku to the common licence, then adopt kafkade-core's migration runner. This is
toku's short spec required by kafkade-core spec 003, decision D4. Scope, in this order: 1. Licence (kafkade-core
FR-022): MIT to AGPL-3.0-only plus the names policy, following 'Changing an app', merged as its own pull request before
anything else here. 2. Adoption, after kafkade-core v0.1.0 is released: kafkade-store from the v0.1.0 tag, rusqlite
0.44, refinery removed, the toku-library (27 steps) and toku-sync-server (10 steps) sets as explicit lists, carrying
over refinery-made libraries once (D3), library_check.rs reading the runner's progress, older-step tests on
migrate_to, the fingerprint test (D2), and the AGENTS.md migration rule naming the runner. toku is paused on everything
except security fixes and this work."

This spec covers only toku's own changes. The runner, its behaviour and its decisions belong to kafkade-core, and this
spec links to them rather than repeating them:

- [kafkade-core spec 003](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/spec.md)
  (the runner, FR-001 to FR-023, decisions D1 to D4)
- [its plan](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/plan.md) and
  [tasks T023 to T034](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/tasks.md)
  (toku's part)
- [what fond and toku change](https://github.com/kafkade/kafkade-core/blob/main/specs/003-store-migration-runner/contracts/app-adoption.md)
  (the adoption contract, cited below as "the contract")
- [Changing an app](https://github.com/kafkade/kafkade-core/blob/main/docs/licensing.md#changing-an-app) in
  kafkade-core's licensing decision, and its [names policy](https://github.com/kafkade/kafkade-core/blob/main/TRADEMARKS.md)

Nothing here is built. A requirement that rests on a decision names it, such as (D1).

## User Scenarios & Testing *(mandatory)*

### User Story 1 - toku is under the common licence (Priority: P1)

Anyone who reads toku's repository, or receives a build, sees one licence, AGPL-3.0-only, and a names policy that keeps
"toku" and its icon for kafkade's own builds. Code, fonts and data that came from elsewhere keep their own terms, and
every dependency toku ships with allows the new licence.

**Why this priority**: kafkade-core requires it before toku installs any shared package (kafkade-core FR-022), so the
adoption in User Story 2 can't merge without it. It merges as its own pull request, first.

**Independent Test**: In a checkout with only this story's change, every package reports AGPL-3.0-only, the licence
check passes on the dependencies the app ships, and no current document still says toku is MIT.

**Acceptance Scenarios**:

1. **Given** the workspace, **When** each package's licence is read, **Then** every one says AGPL-3.0-only, and the
   repository's licence file is the AGPL-3.0 text.
2. **Given** the dependencies the iPhone and Mac app ships, **When** the licence check runs, **Then** it passes, and
   any licence it had to allow beyond the usual permissive ones is allowed as D1 decides.
3. **Given** the README, contribution guide, agent instructions, product summary, brand guidelines and roadmap,
   **When** someone reads what licence toku uses, **Then** each says AGPL-3.0-only and points to the names policy,
   and none still says MIT.
4. **Given** the changelog, **When** someone reads `Unreleased`, **Then** it notes the change of licence and that
   versions released before it stay available under MIT.
5. **Given** a pull request that adds a dependency whose licence isn't allowed, **When** its required checks run,
   **Then** they fail and name the dependency and its licence (D2).

---

### User Story 2 - toku migrates with the shared runner (Priority: P1)

toku's library and its sync server bring their databases up to date with kafkade-core's runner instead of `refinery`.
Their 27 and 10 migration steps don't change. Test libraries made by earlier builds open as before, and the newer
SQLite library fixes the SQLCipher advisory that toku ignores today (#291).

**Why this priority**: It's what kafkade-core spec 003 asks of toku, and it's the only way toku gets the SQLite fix
behind #291. toku is paused on everything else until it's done.

**Independent Test**: With kafkade-core v0.1.0 released and User Story 1 merged, toku's required checks pass, including
the SQLCipher build and every migration test, `refinery` no longer appears in toku's dependencies, and the SQLite
library is version 0.44 only.

**Acceptance Scenarios**:

1. **Given** an empty library, **When** the app opens it, **Then** all 27 steps run and the library is marked as a
   `toku-library` file at step 27. The same holds for an empty sync-server database, with `toku-sync-server` and 10
   steps.
2. **Given** a library made by an earlier build, with `refinery`'s history at step 27, **When** the new build opens it,
   **Then** it is carried over once: its tables and rows are unchanged, it is marked at step 27, and `refinery`'s
   history is gone. Opening it again changes nothing.
3. **Given** a library made by an earlier build at a lower step, **When** the new build opens it, **Then** it is carried
   over at that step, and only the later steps run.
4. **Given** a library whose `refinery` history is past step 27, or that is marked as another set, **When** the new
   build opens it, **Then** it is refused and left exactly as it was.
5. **Given** a library someone picks to move in, **When** toku checks it, **Then** the check reports the step the
   library has reached, from the runner's progress, and doesn't change the library.
6. **Given** the tests that build a library at an older step, **When** they run, **Then** they stop at that step with
   the runner and pass as before.
7. **Given** a released migration file edited by one character, **When** the tests run, **Then** the fingerprint test
   fails and names the step (kafkade-core D2).
8. **Given** the agent instructions, **When** a contributor reads how to write a migration, **Then** they name the
   runner, and nothing current still says to use `refinery`.

### Edge Cases

- **A dependency's licence isn't on the allow-list.** The current finding is `sqlcipher-src`, the SQLite build inside
  the app, which declares `MIT AND BSD-3-Clause AND blessing AND WTFPL`. Both extra terms are public-domain style and
  compatible with the AGPL. It is allowed as D1 decides, never by turning the check off.
- **A licence only a dormant crate uses.** `quoted_printable` (0BSD), through `lettre` in the dormant sync relay, is
  outside the shipped graph. It matters only if D2 extends the check to the whole workspace.
- **A library carried over and then opened by an older build.** The older build sees no `refinery` history and tries
  step 1, which fails because the tables exist. Unverified whether it leaves an empty history table behind; planning
  checks this. It must never reset or delete the library.
- **The app stops during the carry-over.** Recording the step and removing `refinery`'s history happen together, so on
  the next start the library is either still unmarked with its history, and is carried over again, or fully carried
  over.
- **A picked library made by an earlier build, not yet carried over.** The check reads, without changing it, the step
  `refinery`'s history records, the same step the carry-over would record. This reading goes when the carry-over code
  goes.
- **An encrypted library.** The app unlocks it before the carry-over or the runner sees it, as today.
- **A sync-server database picked as a library, or the reverse.** Refused as another set, unchanged.

## Requirements *(mandatory)*

### Functional Requirements

#### Licence (User Story 1, its own pull request)

- **FR-001**: Every toku package MUST declare `AGPL-3.0-only`, and the repository's licence file MUST be the AGPL-3.0
  text (kafkade-core FR-022).
- **FR-002**: toku MUST add a names policy as `TRADEMARKS.md`, adapted from kafkade-core's, covering "toku", its mark,
  wordmark and app icon.
- **FR-003**: The spec's list of material from elsewhere (see Current behavior) MUST be checked in planning and each
  item MUST keep its own terms. Where a licence file isn't already alongside, its terms MUST be named in the README's
  acknowledgments.
- **FR-004**: The licence check MUST allow `AGPL-3.0-only` and every licence the shipped dependencies use, and MUST
  pass. A licence outside the usual permissive set MUST be allowed as D1 decides.
- **FR-005**: The licence check MUST run as D2 decides, so that a later dependency with a disallowed licence fails a
  required check.
- **FR-006**: The README, `CONTRIBUTING.md`, the License line in `AGENTS.md`, `PRODUCT.md`, the brand guidelines' licensing
  section, and the licence decision in `ROADMAP.md` MUST say AGPL-3.0-only and link the names policy. The roadmap's
  MIT decision MUST be marked as replaced on 2026-12-26, linking kafkade-core's licensing decision.
- **FR-007**: The contribution guide and README MUST say that outside code isn't accepted until there's a rule for it,
  as kafkade-core's licensing decision says, instead of "contributions welcome".
- **FR-008**: The changelog MUST note the change and its date under `Unreleased`, and that versions released before it,
  including the crates published to crates.io, stay available under MIT.
- **FR-009**: Records of the past (ADRs, validation reports, released changelog entries) MUST stay as written.

#### Adoption (User Story 2, after kafkade-core v0.1.0 exists)

- **FR-010**: toku MUST install `kafkade-store` from the `v0.1.0` tag, as kafkade-core's
  [conventions](https://github.com/kafkade/kafkade-core/blob/main/docs/conventions.md#using-a-release-in-an-app) show,
  and allow only kafkade-core as a source from GitHub (kafkade-core FR-023).
- **FR-011**: toku MUST move the SQLite library to 0.44, keep the SQLCipher build the app ships, and no longer depend on
  `refinery` (kafkade-core FR-016).
- **FR-012**: The RUSTSEC-2026-0502 ignore MUST be removed from the security audit and the weekly audit once the newer
  SQLCipher build no longer has it, closing #291. Planning confirms the fixed version is what 0.44 pulls in.
- **FR-013**: The library and sync-server migration sets MUST be explicit lists named `toku-library` (27 steps) and
  `toku-sync-server` (10 steps), keeping `refinery`'s step numbers. The migration files MUST NOT change (kafkade-core
  FR-015).
- **FR-014**: Both sets MUST carry over a database made with `refinery` once, as section 4 of the contract and
  kafkade-core D3 say: only an unmarked database with `refinery`'s history, recorded at its highest step with the
  history removed in one change, then migrated. Anything else is refused, never reset or replaced. The code MUST be
  marked as temporary.
- **FR-015**: The library check MUST read a library's step from the runner's progress without changing it, and for an
  unmarked library with `refinery`'s history, from that history, until the carry-over code is removed.
- **FR-016**: The runner's failures MUST map to toku's own storage errors without exposing library contents.
- **FR-017**: Every test that migrates to an older step MUST use the runner's partial migration.
- **FR-018**: Tests MUST show, for both sets, that a database made as `refinery` did is carried over with its tables and
  rows, ends without `refinery`'s history, and that one past the last step is refused unchanged.
- **FR-019**: A fingerprint test MUST cover both sets' released steps, as kafkade-core D2 decides, and MUST fail when a
  released migration file changes.
- **FR-020**: Every current description of `refinery` MUST name the runner instead: `AGENTS.md` (architecture,
  conventions and the persisted-formats paragraph), `ROADMAP.md`, the validation note that ties the advisory to
  `refinery`, and the changelog under `Unreleased`. ADRs stay as history.
- **FR-021**: toku's required checks MUST pass, including the SQLCipher build and the app's tests (kafkade-core
  FR-019).

### Key Entities

- **Migration set**: `toku-library` (the app's library, 27 steps) or `toku-sync-server` (the dormant relay's database, 10
  steps). Each is a name and its ordered steps.
- **Progress**: the set a database belongs to and the last step it reached, kept in the database by the runner.
- **`refinery` history**: what earlier builds recorded. Read once by the carry-over, then removed.
- **Licence allow-list**: the licences toku's dependencies may use, and any exception for one dependency.
- **Fingerprint list**: one committed fingerprint per released step, for each set.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: All 12 packages report AGPL-3.0-only, and a search of current documents finds no statement that toku is
  MIT outside the history FR-009 keeps.
- **SC-002**: The licence check passes on the shipped dependencies, with 0 licences allowed beyond what D1 records.
- **SC-003**: All 8 acceptance scenarios of User Story 2 pass, on encrypted and plain libraries.
- **SC-004**: `refinery` appears 0 times in toku's dependency tree, and the SQLite library appears at one version, 0.44.
- **SC-005**: The security audit passes with no ignore for RUSTSEC-2026-0502, and #291 can close.
- **SC-006**: kafkade-core's version check reads toku on `v0.1.0` and reports nothing unknown about it
  (kafkade-core SC-005).

## Assumptions

- No one holds real data in toku yet; test libraries are the maintainer's own. So carrying over (kafkade-core D3)
  protects test libraries, not people's data.
- The maintainer holds the copyright to all of toku's code. Git history shows only the maintainer, dependabot's version
  bumps, and commits made with Copilot, so no one else's consent is needed to relicense.
- The repository is public, so the source the AGPL asks for is already offered to anyone who gets a build.
- kafkade-core v0.1.0 doesn't exist yet. User Story 2 can't start until it does; User Story 1 doesn't wait for it.
- The links to kafkade-core spec 003 resolve once that spec merges on kafkade-core's `main`; it is written but not yet
  committed there.
- The licence check covers the graph the app ships (`toku-ffi` with SQLCipher, Apple targets, no dev-only
  dependencies), as the security audit already does, unless D2 says otherwise.
- toku stays paused on everything except security fixes and this work, as kafkade-core spec 003 says, until its SC-006
  holds for toku.

## Traceability *(mandatory)*

- **Release requirements**: None of R-01 to R-15 or N-01 to N-10 change. The work keeps N-05 (CI, including the shipped
  SQLCipher build) passing and serves kafkade-core FR-015 to FR-019, FR-022 and FR-023.
- **Issue**: None yet; #291 (the SQLCipher advisory) closes with User Story 2.
- **Related ADRs**: [ADR-002](../../docs/adr/002-database-schema.md) chose `refinery`; it stays as history. No new ADR:
  the licence and the runner are decided in kafkade-core.

## Current behavior and evidence *(mandatory)*

Checked on 2026-12-26 against toku's `main`.

| Surface | Current behavior | Source |
| --- | --- | --- |
| Licence | MIT, in the licence file and the workspace `license`, which all 12 packages inherit. Eight crates are on crates.io under MIT: core, db, import, meta and export at 0.4.0; sync-client, cli and web at 0.3.2 | `LICENSE`, `Cargo.toml:37`, `crates/*/Cargo.toml`, crates.io API |
| Licence statements | MIT in the README (twice), `CONTRIBUTING.md`, `AGENTS.md` (License line), `PRODUCT.md`, the brand guidelines, and the roadmap's decision table and licence section | `README.md:81,152`, `CONTRIBUTING.md:87`, `AGENTS.md:65`, `PRODUCT.md:42`, `brand/brand-guidelines.md:141`, `ROADMAP.md:43,194,1178,1734` |
| Licence check | None. `deny.toml` checks advisories only, on `toku-ffi` with SQLCipher for Apple targets | `deny.toml`, `.github/workflows/validate.yml:300` |
| Shipped dependencies | With a trial allow-list of AGPL-3.0-only, MPL-2.0 and 14 permissive licences, the check refuses only `sqlcipher-src` 419.0.6 (`blessing`, `WTFPL`). The newest, 422.0.0, declares the same. MPL-2.0 code (`option-ext`, `cbindgen` at build time) has no "incompatible with secondary licenses" notice | `cargo deny check licenses` with a temporary config, 2026-12-26 |
| Whole workspace | Adds only `quoted_printable` 0.5.2 (0BSD), through `lettre` in the dormant `toku-sync` | same, `--workspace --all-features` |
| From elsewhere | IBM Plex and Space Grotesk fonts (SIL OFL 1.1, licence files alongside); Open Library API responses saved as test fixtures; a sample Goodreads export in test fixtures. No vendored code, crypto test vectors, or Swift packages found. Planning confirms each | `brand/fonts/`, `crates/toku-meta/tests/fixtures/`, `crates/toku-import/tests/fixtures/goodreads/` |
| Migrations | `refinery` runs 27 library steps and 10 sync-server steps, with SQLite library 0.41 | `crates/toku-db/src/database.rs:11`, `crates/toku-sync/src/db.rs:8`, `Cargo.toml:52` |
| Library check | Reads the highest step from `refinery_schema_history`, read-only | `crates/toku-db/src/library_check.rs:108` |
| Older-step tests | Use `refinery`'s target version: steps 25, 20, 10 and 4 | `tests/migration_v26.rs:44`, `reading.rs:1070`, `library_check.rs:360`, `library_query.rs:1191` (in `crates/toku-db`) |
| Errors | `DbError::Migration` wraps `refinery::Error` | `crates/toku-db/src/error.rs:7` |
| Advisory | RUSTSEC-2026-0502 is ignored because `refinery` caps the SQLite library at 0.41 | `deny.toml`, `.cargo/audit.toml`, #291 |
| Database markers | toku doesn't use `user_version` or `application_id`, which the runner uses for progress | search of `crates/` |
| Older builds | Step 1 creates tables without "if not exists", so an older build can't run it over a carried-over library | `crates/toku-db/migrations/V1__initial_schema.sql` |
| Contributors | Only the maintainer, dependabot and Copilot appear in history | `git log` |

## Data, security, and recovery *(mandatory)*

- **Persisted data and migrations**: Changed by User Story 2 only. Libraries and sync-server databases stop keeping
  `refinery`'s history and record progress in the database itself. Tables, steps, the backup format and the sync
  protocol don't change. Libraries made by earlier builds are carried over once (FR-014). User Story 1 changes no data.
- **Encryption, keys, and secrets**: Unchanged. The app unlocks the library before the runner sees it. The newer
  SQLCipher build fixes RUSTSEC-2026-0502 (#291).
- **Interruption and recovery**: Each step, and the carry-over, is all or nothing. After a stop, the next open finds the
  library as it was before the unfinished change and continues.
- **Privacy**: Failures name a set and a step, never library contents. The licence change has no privacy effect.

## Out of scope

- The runner itself, and anything else in `kafkade-store`.
- Changing any table or migration step.
- fond's licence and adoption, and the other apps.
- Publishing toku's crates again, and re-licensing the versions already released.
- Removing the carry-over code; it goes once no test library from before the change can exist.
- Any other toku work, while toku is paused.

## Decisions

### D1: How `sqlcipher-src`'s extra licence terms are allowed

The SQLite build the app ships declares `MIT AND BSD-3-Clause AND blessing AND WTFPL`. `blessing` is SQLite's
public-domain dedication and `WTFPL` is a permissive licence the FSF lists as GPL-compatible, so both allow the AGPL.
The licence check still refuses them until they're allowed.

- **Options**:
  - **A: an exception for `sqlcipher-src` only.** Any other dependency using either term is refused until someone looks
    at it.
  - **B: allow both terms everywhere.** Simpler, but a new dependency could bring them in unnoticed.
- **Recommendation**: **A**. It keeps the allow-list to licences toku has reviewed, and the newer `sqlcipher-src` that
  User Story 2 brings in declares the same terms, so the exception carries over.
- **Status**: Decided by the maintainer on 2026-12-26: **A. An exception for `sqlcipher-src` only**

### D2: Where the licence check runs

`deny.toml` has no licence section, and CI runs only the advisory check.

- **Options**:
  - **A: add licences to the gating security audit,** on the graph the app ships. The job keeps its name, so the
    required checks in `kafkade/github-infra` don't change.
  - **B: A, and also check the whole workspace** in the non-gating CLI and dormant crates job. It also needs `0BSD`
    allowed for the dormant relay.
  - **C: only by hand,** when dependencies change.
- **Recommendation**: **A**. It protects what toku ships, matches how the security audit is scoped, and needs no change
  to branch protection. The dormant crates' licences were checked here, and are checked again if they're revived.
- **Status**: Decided by the maintainer on 2026-12-26: **A. In the gating security audit, on the shipped graph**

## Approval

| Date | Gate | Decision |
| --- | --- | --- |
| 2026-12-26 | Spec | Accepted by the maintainer, with D1 and D2 as recommended. Planning and implementation aren't authorized by this |
| 2026-12-26 | Spec revision | The carry-over of `refinery`-made databases removed, ordered by the maintainer ("remove the refinery carry-over in fond and toku"): no kafkade app has real-world data |
