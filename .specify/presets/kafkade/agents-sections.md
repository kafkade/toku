# AGENTS.md sections for repositories using this preset

Copy these two sections into the repository's `AGENTS.md` when adopting the
preset, replace the bracketed placeholders, and adapt the details to the
repository. `AGENTS.md` stays the authority; this file is the shared starting
wording, so repositories using the preset describe the workflow the same way.
When this wording changes, update each repository's `AGENTS.md` deliberately.

Placeholders:

- `[RELEASE_CONTRACT]`: the release scope document with requirement IDs, for
  example `docs/release-alpha.md`.
- `[ADR_DIR]`: where ADRs live, for example `docs/adr/`.
- `[RELEASE_SECTION]`: the `AGENTS.md` section that describes how releases
  are prepared, if any.
- `[PERSISTED_FORMATS]`: the persisted formats with their own version numbers,
  for example database schema and backup archive versions.

---

## Spec-Driven Workflow

This repository uses [Spec Kit](https://github.com/github/spec-kit) with the
kafkade preset (`presets/kafkade` in `kafkade/agentkit`).
`.specify/memory/constitution.md` points back to this file; this file stays
authoritative. The Claude integration's skills in `.claude/skills/` serve both
Claude Code and Copilot CLI.

Choose the lightest layer that is safe:

1. **Release contract:** requirement IDs in `[RELEASE_CONTRACT]`. Scope
   changes need maintainer approval.
2. **Issue:** the default for one PR-sized change, with scope, requirement
   IDs, and acceptance criteria.
3. **Spec Kit feature** in `specs/NNN-short-name/`, created with
   `/speckit-specify`, `/speckit-plan`, `/speckit-tasks`, and
   `/speckit-implement`. Required when a change touches persisted data,
   migrations, or file formats; encryption, keys, backup, recovery, or sync;
   a foreign-function or other cross-language surface; adds a user journey;
   spans several PRs; or has open decisions with real trade-offs.
4. **ADR** in `[ADR_DIR]` for lasting trade-offs found while planning;
   `Proposed` until the maintainer accepts it.

Run one Spec Kit command per maintainer request, then stop. The maintainer
accepts the spec before planning and the plan before tasks, and separately
authorizes implementation. Record an approval in an artifact's Approval table
only when the maintainer states it. Optional `/speckit-clarify`,
`/speckit-analyze`, and `/speckit-checklist` runs do not replace approval.

Spec Kit's Git extension is not installed; do not install it. Do not edit
generated files under `.specify/` or `.claude/skills/` by hand; change the
preset in agentkit and update it with `specify preset update`. Spec Kit's
scripts need a Python with PyYAML: if a command reports that PyYAML is
required, set `SPECKIT_PYTHON_EXECUTABLE` as the preset README describes
rather than installing packages into the system Python.

## Specs and releases

A spec is not a release. Specs and issues add user-facing entries under
`Unreleased` in `CHANGELOG.md` as they merge. The maintainer cuts a release
when a coherent set is ready (a roadmap or release-contract stage, or a build
worth installing), following `[RELEASE_SECTION]`. Choose the bump from what
accumulated:

- Before 1.0: features or incompatible changes bump the minor version;
  fixes-only releases bump the patch.
- From 1.0: Semantic Versioning, with incompatible changes as major.

Release notes name the specs they include and call out persisted format
changes that older builds can't read. `[PERSISTED_FORMATS]` stay independent
of the app version.
