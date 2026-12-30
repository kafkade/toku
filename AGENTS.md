# Agent Instructions for Toku

## Project Overview

Toku (読く — Japanese for "to read") is a private, offline-first personal book manager. It combines the metadata depth of Calibre, the reading tracking of Goodreads, and the analytics of StoryGraph — without any social features. Phases 0–7 are complete (CLI, imports, analytics, web dashboard, native apps, file management, and sync). A watchOS companion app is planned (tracked in #178).

## Non-Negotiable Constraints

Every code contribution, architecture decision, and feature design must uphold these:

1. **Local-first** — The app must work fully offline. All core features (library management, reading tracking, statistics, search, import, export) function without an internet connection, an account, or an Apple ID. Network access is only for optional metadata enrichment (Open Library lookups and covers) and opt-in sync (CloudKit for the Apple apps, carrying only client-encrypted ops).
2. **No social features** — No friends, followers, feeds, book clubs, or shared reviews. This is a personal tool. The user is the sole audience for their data.
3. **User data ownership** — The user owns 100% of their data in portable, open formats. Full export at any time. No vendor lock-in.
4. **Import as a superpower** — Importing from Goodreads, Calibre, and StoryGraph must be frictionless, idempotent, and lossless. Import quality is a first-impression feature.
5. **iPhone + Mac first** — The native SwiftUI app for iPhone and macOS is the primary interface (re-baselined in [ADR-017](docs/adr/017-iphone-mac-first-product-direction.md)). Rust stays the core; Swift holds only UI and platform glue. The CLI is kept as an unreleased developer tool (non-gating CI build, scratch libraries only); the web dashboard, OPDS, Windows desktop, sync relay, file management, and watchOS are dormant until revived.

## Current Scope

The alpha scope, requirement IDs (R-xx / N-xx), and release gate live in [`docs/release-alpha.md`](docs/release-alpha.md), tracked by the GitHub milestone *Alpha — toku iPhone + Mac (personal)*. Where `ROADMAP.md` or older ADRs disagree on scope or platform priority, `docs/release-alpha.md` wins. Reference requirement IDs in issues, PRs, and tests. The order of work lives in the open `Roadmap:` issue (now #361): an ordered list with matching sub-issues, a session's handoff issue first; it owns only the order, not scope. When a stage ships, close its roadmap and open the next one.

## Architecture

Cargo workspace with 12 crates:

- `toku-core/` — Domain models, traits, state machine, statistics engine. Pure Rust, no I/O. Compiles to native, WASM, FFI.
- `toku-db/` — SQLite persistence, schema migrations (kafkade-core's runner, `kafkade-store`), FTS5 full-text search.
- `toku-import/` — Import implementations: Goodreads CSV, Calibre metadata.db, StoryGraph.
- `toku-meta/` — Metadata fetching: Open Library API (primary), Google Books (fallback). Cover image downloading.
- `toku-files/` — Ebook file management: association, SHA-256 integrity verification, disk organization, and format conversion (via Calibre's `ebook-convert`).
- `toku-cli/` — CLI binary (clap v4). Unreleased developer tool during the alpha (see `docs/release-alpha.md`, OD-1).
- `toku-export/` — Export implementations: CSV, JSON, Markdown, BibTeX, canonical backup.
- `toku-ffi/` — C FFI bindings for Swift/Kotlin via `cbindgen`. Used by macOS and iOS apps.
- `toku-web/` — Axum + maud web server. Library views, statistics dashboard, import wizard, OPDS catalog. Started via `toku serve`.
- `toku-desktop/` — Tauri v2 Windows desktop app wrapping the web UI.
- `toku-sync/` — Self-hostable, zero-knowledge sync relay server (stores only client-encrypted ciphertext).
- `toku-sync-client/` — Client-side sync engine: end-to-end encryption, HLC-based conflict resolution, and op propagation.

### Data Boundary Rule

| Data Type | Storage | Network? |
|---|---|---|
| User's book library, reading sessions, notes, ratings | Local SQLite — plaintext at rest (OS full-disk encryption only; app-level DB encryption, always on, comes with the shared storage: ADR-020) | Never sent unless sync opted in |
| Book metadata from APIs | Cached locally after fetch | Open Library / Google Books (optional) |
| Cover images | Per-device cache (the app's caches directory), content-addressed (SHA-256); never synced or backed up | Fetched from Open Library on add and on view (paced, backed off); fetched again if the system clears the cache |
| Import source data (Goodreads CSV, Calibre DB) | Parsed on-device, stored in local DB | Never leaves device |
| Statistics and analytics | Computed locally from user data | Never sent anywhere |

**Where encryption actually applies** — keep these four guarantees distinct; do not conflate them:

- **Local, at rest** — the working `toku.db` is **plaintext**. `Database::open` sets only `journal_mode=WAL` + `foreign_keys=ON`, and `rusqlite` uses bundled SQLite (not SQLCipher), so protection depends entirely on **OS full-disk encryption**. App-level encryption at rest comes when toku adopts kafkade-core's shared storage, and is then always on, with no way to turn it off and no plaintext fallback ([ADR-020](docs/adr/020-shared-vault-format.md)).
- **In transit (self-host / sync)** — network confidentiality relies on **operator-provided TLS**; Toku does not ship its own transport layer.
- **Relay (zero-knowledge E2E)** — the sync relay stores **only client-encrypted ciphertext** and never sees plaintext or keys.
- **Web dashboard** — `toku serve` is a **trusted local server** that holds plaintext while running; treat it as inside your trust boundary.

### Key Data Model Decisions

- **Book = Edition** for MVP. A nullable `work_id` column enables Work grouping in Phase 3.
- **Ratings**: 0–10 integer, displayed as 5★ with half-star increments. Goodreads-compatible.
- **Identifiers**: ISBN-10, ISBN-13, ASIN, Open Library ID, Goodreads ID. Books without ISBNs are fully supported.
- **Contributors**: Author, Editor, Translator, Illustrator, Narrator (audiobooks) — via BookAuthor join table with role enum.
- **Provenance**: Every metadata field tracks its source (user entry, Goodreads import, Open Library API) and timestamp. User edits always take precedence.

## Conventions

- **License**: AGPL-3.0-only, with the names policy in [`TRADEMARKS.md`](TRADEMARKS.md), following kafkade-core's [licensing decision](https://github.com/kafkade/kafkade-core/blob/main/docs/licensing.md). Dependencies must allow AGPL-3.0 (`deny.toml`'s licence allow-list); outside code isn't accepted yet
- **PR title format**: `feat:`, `fix:`, `docs:`, `test:`, `refactor:`, `chore:`
- **Commit trailer**: Include `Co-authored-by: Copilot <223556219+Copilot@users.noreply.github.com>` when Copilot contributes
- **Error handling**: `thiserror` for library crates, `anyhow` for CLI binary. No `unwrap()` in user-facing paths.
- **CLI output**: Respect `NO_COLOR` env var. Support `--format table|json|csv` for all list commands.
- **Database migrations**: Use kafkade-core's migration runner (`kafkade-store`): each set is an explicit list of steps (`LIBRARY_MIGRATIONS` in `crates/toku-db/src/database.rs`, `SYNC_SERVER_MIGRATIONS` in `crates/toku-sync/src/db.rs`) that include the SQL files. A released step never changes; add a new step and its fingerprint (the fingerprint tests fail otherwise). Progress lives in the file header (`user_version`, `application_id`), not a table. A file that isn't the set's, including one an earlier build made with `refinery`, is refused unchanged, never reset or replaced; there is no carry-over. Migrations are idempotent.
- **Import idempotency**: Every importer stores source IDs (e.g., `goodreads_id`) for dedup on re-import. User edits are never overwritten.

## Spec-Driven Workflow

toku uses [Spec Kit](https://github.com/github/spec-kit) v1.5.0 with the kafkade preset (`presets/kafkade` in `kafkade/agentkit`). `.specify/memory/constitution.md` points back to this file; this file stays authoritative. The Claude integration's skills in `.claude/skills/` serve both Claude Code and Copilot CLI.

Choose the lightest layer that is safe:

1. **Release contract:** requirement IDs (R-xx / N-xx) in `docs/release-alpha.md`. Scope changes need the maintainer's approval; IDs stay stable (add new IDs, never renumber).
2. **Issue:** the default for one PR-sized change, with scope, requirement IDs, and acceptance criteria.
3. **Spec Kit feature** in `specs/NNN-short-name/`, created with `/speckit-specify`, `/speckit-plan`, `/speckit-tasks`, and `/speckit-implement`. Required when a change touches persisted data or `toku-db` migrations; file, export, or backup formats; encryption, keys, backup, or recovery; the `toku-ffi` C surface or its TokuKit wrappers; sync ops or their merge rules; adds a user journey (J-xx); spans several PRs; or has open decisions with real trade-offs.
4. **ADR** in `docs/adr/NNN-short-name.md` (titled `ADR-NNN`, numbered after the highest existing one) for lasting trade-offs found while planning; `Proposed` until the maintainer accepts it. Spec numbers and ADR numbers are separate sequences.

Run one Spec Kit command per maintainer request, then stop. The maintainer accepts the spec before planning and the plan before tasks, and separately authorizes implementation. Record an approval in an artifact's Approval table only when the maintainer states it. Optional `/speckit-clarify`, `/speckit-analyze`, and `/speckit-checklist` runs do not replace approval.

Each Spec Kit feature lives on its own branch. `/speckit-specify` creates it through Spec Kit's Git extension, from the default branch, with the same `NNN-short-name` as its spec directory. Use `/speckit-kafkade-switch` to move between features: it stashes unfinished work under the branch's name, switches, fast-forwards, restores that branch's stash, and points `.specify/feature.json`, which Git ignores, at the branch's spec. The preset replaces the extension's auto-commit with `/speckit-git-commit`, which stages the work and proposes a commit without making it. Do not edit generated files under `.specify/` or `.claude/skills/` by hand; change the preset in agentkit and refresh it with `specify preset update kafkade --dev ~/dev/kafkade/agentkit/presets/kafkade`. Spec Kit's scripts need a Python with PyYAML: if a command reports that PyYAML is required, set `SPECKIT_PYTHON_EXECUTABLE` as the preset README describes rather than installing packages into the system Python. CI's *Markdown lint* job covers every `.md` file, including `specs/` and `.specify/`; the generated skills under `.claude/` and the installed extension and preset copies under `.specify/extensions/` and `.specify/presets/` are excluded in `.markdownlint-cli2.jsonc`.

## Specs and releases

A spec is not a release. Specs and issues add user-facing entries under `## [Unreleased]` in `CHANGELOG.md` as they merge. The maintainer cuts a release when a coherent set is ready (a `docs/release-alpha.md` stage, or a build worth installing through TestFlight), following Releasing below. Choose the bump from what accumulated:

- Before 1.0: features or incompatible changes bump the minor version; fixes-only releases bump the patch.
- From 1.0: Semantic Versioning, with incompatible changes as major.

Release notes name the specs they include and call out persisted format changes that older builds can't read. The persisted formats keep their own versions, independent of the app version: the database schema (migration steps in `crates/toku-db/migrations/`, run by kafkade-core's runner), the backup format (`BACKUP_FORMAT_VERSION`), and the sync protocol and encryption envelope (`SYNC_PROTOCOL_VERSION`, `ENCRYPTION_ENVELOPE_VERSION`).

## Git Policy

**Agents never create a commit; the maintainer makes every one.** Within that rule, agents may:

- read Git state, and `git fetch`;
- stage with `git add`;
- create and switch branches with `git switch`, `/speckit-specify`, and `/speckit-kafkade-switch`;
- `git stash push` with a message, and `git stash pop` or `git stash apply`;
- update with `git pull --ff-only`;
- push a feature branch the maintainer has committed to, with `git push -u origin <branch>` the first time.

Agents never commit or amend, merge, rebase, cherry-pick, revert, reset, restore or check out files over changes, clean, tag, drop or clear stashes, delete branches, force-push, or push the default branch. They don't create or change pull requests, issues, or milestones unless the maintainer asks.

After each change, stage it and propose a commit as `/speckit-git-commit` describes: show the staged files and a ready `git commit -m '…'` command with a message in this repository's commit style, then stop. The maintainer reviews, edits, and runs it.

## CI / Infrastructure Dependency

**Branch protection for this repo is managed via Terraform in `kafkade/github-infra` (`repos/toku/main.tf`).** The `required_status_checks` list must match the job names in `.github/workflows/validate.yml`; it is `["Validate"]` (the stale `Rust (...)` contexts were removed in #263, matching the live ruleset). If you rename, add, or remove CI jobs that are used as merge gates (currently `Validate`), the corresponding IaC config must be updated or PRs will be permanently blocked. Always flag this when proposing workflow changes.

Gating CI covers the **active package set** only (`ACTIVE_PACKAGES` in `validate.yml`, kept in sync with `default-members` in `Cargo.toml`): test, clippy, and MSRV run with explicit `-p` flags, `cargo fmt --all` stays workspace-wide, and the *Security audit* job runs `cargo deny` (`deny.toml`) on the shipped graph (`toku-ffi` with `sqlcipher`, Apple targets). The CLI developer tool and dormant crates build in the *CLI and dormant crates (non-gating)* job, which is deliberately not in `Validate.needs`; the weekly `audit.yml` still audits the whole lockfile. `Validate` fails closed: it needs `Detect changes` to succeed and every other needed job to succeed or be skipped because its own output of `Detect changes` is `false` (#335). Each Rust test OS is its own job (not a matrix) so the gate sees each result.

The jobs that need a Mac run on pull requests, nightly, and by hand, not on pushes to `main`: the branch rules require pull requests to be up to date, so a merge has been tested already. A pull request runs the key UI journeys and the UI test classes it edits; the whole suite runs nightly, with the label `full-ui`, or by hand, and must have passed on the release commit: see [`docs/ci-ui-tests.md`](docs/ci-ui-tests.md). Apple's accessibility audits never run on a pull request without that label, not even when it edits them, and never block one, because their verdicts vary from run to run; at night their findings open an issue of their own. `ci-retry.yml` (not a required check) reruns jobs that never got a Mac.

## Releasing

Releases follow a **two-phase, PR-based flow** driven by a machine-global, repo-agnostic helper (`rust-release.sh`, aliased to `release` — not tracked in-repo). Agents must respect the Git Policy above: perform the **prepare** file edits, but never commit or tag.

- **Phase 1 — prepare (in a feature branch / release PR).** `release prepare <major|minor|patch>` bumps `[workspace.package] version` and every internal `toku-*` path-dep version in `[workspace.dependencies]`, refreshes `Cargo.lock`, and stamps `CHANGELOG.md` (`[Unreleased] → [x.y.z] - <date>`, plus compare links). It does **not** commit, tag, or push — the resulting diff *is* the release PR. An agent may reproduce these edits by hand (equivalent to the script) and leave them uncommitted for review. The phase is idempotent: re-running when already prepared is a no-op.
- **Phase 2 — tag (on the default branch, after the PR merges).** `release tag [--push]` verifies the version is already stamped, then creates the annotated `vX.Y.Z` tag at the merge commit and (with `--push`) pushes it. Since the alpha cutoff (#263), a tag no longer publishes CLI binaries, crates, or relay images (it still starts `testflight.yml`, a no-op until its signing secrets exist). This is a human/maintainer step — agents never tag or push.
- **Alpha cutoff (done, #263).** Per `docs/release-alpha.md` (containment), `release.yml` and `docker.yml` moved to `.github/dormant-workflows/`, where GitHub cannot run them (neither tag push nor manual dispatch). Automated crates.io publishing is suspended with them; reviving it needs a separately approved, dependency-closed allowlist, not the old workflow minus `toku-cli`. The CLI and dormant crates have `publish = false`. The prepare/tag flow stays; alpha builds ship to the owner through TestFlight (#280).

Conventions:

- During normal work, only accumulate user-facing entries under `## [Unreleased]`; the version bump + changelog stamp happen solely at release time (Phase 1), never per-PR.
- Because the library crates were published to crates.io (and may be again), `[workspace.dependencies]` path deps carry an explicit `version = "x.y.z"` (required to publish a path dep). These **must stay in lockstep** with `[workspace.package] version` — the helper keeps them synced on every `prepare`. Do not hand-edit one without the other; a lone drift stays invisible within a patch range (`^0.3.0` matches `0.3.x`) and only breaks at the next minor/major bump.
- Before cutting, confirm the git tag matches `Cargo.toml` and that no CI job names changed (see CI / Infrastructure Dependency).

## Reference Documents

- Full product roadmap: `ROADMAP.md`
- Architecture Decision Records: `docs/adr/`
- Feature specs (Spec Kit): `specs/NNN-short-name/`; see Spec-Driven Workflow
- CLI command reference: see ADR-003 (`docs/adr/003-cli-design.md`)
- Brand (logo, app-icon sources, lockups): `brand/brand-guidelines.md`. Every file in `brand/` except that page is generated in kafkade's private brand repository and copied in; never edit, regenerate, or add them here. CI checks them against `brand/SHA256SUMS`. Ask the maintainer for any change to the mark.
