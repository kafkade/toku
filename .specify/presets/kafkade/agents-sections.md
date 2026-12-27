# AGENTS.md sections for repositories using this preset

Copy these sections into the repository's `AGENTS.md` when adopting the
preset (the Git Policy section replaces the repository's own Git policy), replace the bracketed placeholders, and adapt the details to the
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

Each Spec Kit feature lives on its own branch. `/speckit-specify` creates
it through Spec Kit's Git extension, from the default branch, with the same
`NNN-short-name` as its spec directory. Use `/speckit-kafkade-switch` to move
between features: it stashes unfinished work under the branch's name,
switches, fast-forwards, restores that branch's stash, and points
`.specify/feature.json`, which Git ignores, at the branch's spec. The preset
replaces the extension's auto-commit with `/speckit-git-commit`, which stages
the work and proposes a commit without making it. Do not edit
generated files under `.specify/` or `.claude/skills/` by hand; change the
preset in agentkit and update it with `specify preset update`. Spec Kit's
scripts need a Python with PyYAML: if a command reports that PyYAML is
required, set `SPECKIT_PYTHON_EXECUTABLE` as the preset README describes
rather than installing packages into the system Python.

## Git Policy

**Agents never create a commit; the maintainer makes every one.** Within
that rule, agents may:

- read Git state, and `git fetch`;
- stage with `git add`;
- create and switch branches with `git switch`, `/speckit-specify`, and
  `/speckit-kafkade-switch`;
- `git stash push` with a message, and `git stash pop` or `git stash apply`;
- update with `git pull --ff-only`;
- push a feature branch the maintainer has committed to, with
  `git push -u origin <branch>` the first time.

Agents never commit or amend, merge, rebase, cherry-pick, revert, reset,
restore or check out files over changes, clean, tag, drop or clear stashes,
delete branches, force-push, or push the default branch. They don't create or
change pull requests, issues, or milestones unless the maintainer asks.

After each change, stage it and propose a commit as `/speckit-git-commit`
describes: show the staged files and a ready `git commit -m '…'` command with
a message in this repository's commit style, then stop. The maintainer
reviews, edits, and runs it.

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
