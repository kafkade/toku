# kafkade Spec Kit preset

A [Spec Kit](https://github.com/github/spec-kit) preset that applies kafkade
conventions on top of Spec Kit's standard spec → plan → tasks → implement
workflow. It changes templates, adds a branch guard to `/speckit-specify`,
turns the Git extension's auto-commit into a commit proposal, and adds one
command; Spec Kit's
scripts and numbering are unchanged, so upgrades keep flowing through.

## What it changes

| Artifact | Strategy | Change |
| --- | --- | --- |
| `constitution-template` | replace | The constitution adopts `AGENTS.md` instead of restating it, and adds approval gates, evidence over claims, Git/tracker boundaries, and "specs are not releases". |
| `spec-template` | wrap | Traceability (release requirement IDs, issue, ADRs), current behavior with evidence, data/security/recovery, out of scope, decisions with recommendations, and an approval log. |
| `plan-template` | wrap | ADRs, data/security/recovery design, a verification matrix (criterion → command → result → evidence), revisions, and an approval log. |
| `tasks-template` | wrap | Tick a task only with evidence, and closing verification and documentation tasks. |
| `speckit.specify` command | prepend | Stash unfinished work, start the feature branch from an up-to-date default branch, name the spec directory after the branch, and propose the spec's commit. |
| `speckit.git.commit` command | replace | Stage the work and propose a commit message and a ready `git commit` command; never commit. |
| `speckit.git.initialize` command | replace | Check for a Git repository; never run `git init` or commit. |
| `speckit.kafkade.switch` command | new | `/speckit-kafkade-switch` switches to another feature's branch and makes it the active feature. |

The spec, plan, and tasks additions use `wrap`: each addendum starts with a
`{CORE_TEMPLATE}` line, where Spec Kit puts its core template, followed
directly by the first heading. The core template already ends with a newline,
so this leaves exactly one blank line; a blank line after the placeholder, or
the `append` strategy (which adds one), makes every generated document fail
markdownlint's MD012. The addenda and `commands/specify-branch.md` are
fragments, so don't lint them on their own: they fail MD022 and MD041.
Repositories install a verbatim copy under
`.specify/presets/kafkade/`, so add that copy to the linter's ignores. With
markdownlint-cli2, in `.markdownlint-cli2.jsonc`:

```jsonc
"ignores": [".specify/presets/**"]
```

The documents generated from the addenda (specs, plans, task lists) are still
linted.

## Branches

The preset needs Spec Kit's bundled Git extension (`requires.extensions` in
`preset.yml`). With it, `/speckit-specify` creates and switches to a feature
branch such as `008-routine-sharing`, numbered past every existing spec and
branch, and the spec goes in `specs/008-routine-sharing/`. The preset's
prepended rules make the agent ask before basing a feature on anything but
the default branch, stash uncommitted work under the current branch's name,
and fast-forward the default branch with `git pull --ff-only` first.

Spec Kit finds the active feature through `.specify/feature.json`, which Git
ignores, not through the branch. `/speckit-kafkade-switch` keeps the two in
step:

- `/speckit-kafkade-switch` with no input lists feature branches and flags a
  branch that doesn't match the active feature.
- `/speckit-kafkade-switch 003` (or a spec directory or any branch name, such
  as `main`) stashes uncommitted work as
  `speckit-kafkade-switch: <branch>`, switches with `git switch` (tracking a
  remote branch if there's no local one), runs `git pull --ff-only`, pops the
  target branch's own stash, and points `.specify/feature.json` at that
  branch's spec.

It never merges, rebases, forces, deletes branches, or drops stashes; a
conflict or a diverged branch stops it with a report.

## Commits

Agents never commit. The preset replaces the extension's auto-commit, whatever
`.specify/extensions/git/git-config.yml` says, with `/speckit-git-commit`: it
stages the work, writes a message in the repository's commit style, and shows
the staged files and a ready command such as:

```bash
git commit -m 'docs(specs): add spec 008 for routine sharing'
```

The maintainer reviews, edits, and runs it. `/speckit-specify` and each phase
of `/speckit-implement` end with such a proposal, and the extension's
`after_*` hooks offer it after the other commands. The preset also replaces
the extension's repository initialization, which commits, with a check.
Pushing is allowed: the agent may push a feature branch once the maintainer
has committed to it, but never force-pushes or pushes the default branch.

## Use it

One-time machine setup. Install the pinned Specify CLI (v1.5.0 is the version
this preset was tested with):

```bash
uv tool install specify-cli --from git+https://github.com/github/spec-kit.git@v1.5.0
```

Spec Kit's scripts compose preset templates with Python and need PyYAML. A
system or Homebrew `python3` usually lacks it, and then `/speckit-specify`
fails with "PyYAML is required to resolve preset template composition".
Point the scripts at the CLI's own Python, which has PyYAML, in your shell
profile:

```bash
export SPECKIT_PYTHON_EXECUTABLE="$(uv tool dir)/specify-cli/bin/python"
```

Then, in a new or existing repository, from its root:

```bash
specify init --here --force --integration claude --script sh \
  --extension git --preset ~/dev/kafkade/agentkit/presets/kafkade
specify preset update kafkade --dev ~/dev/kafkade/agentkit/presets/kafkade
```

`init` installs the extension after the preset, so the extension's commit and
initialize commands overwrite the preset's at first. The `preset update`
reapplies the overrides; rerun it after every `specify extension add git` or
`specify extension update git`. Check with
`head .claude/skills/speckit-git-commit/SKILL.md`: its description should
start with "Stage the work and propose a commit".

`--preset` at init time also seeds `.specify/memory/constitution.md` from this
preset's template. Fill its placeholders (product-truth documents and the
`AGENTS.md` principle sections) with `/speckit-constitution` or by hand.

The Claude integration writes skills to `.claude/skills/`, which both Claude
Code and Copilot CLI read, so one copy serves both agents.

Then add the "Spec-Driven Workflow", "Git Policy", and "Specs and releases"
sections from [`agents-sections.md`](agents-sections.md) to the repository's
`AGENTS.md`, replacing its placeholders and its own Git policy. That file is the shared wording; each repository's
`AGENTS.md` holds its adapted copy and stays authoritative. The constitution's
"Specs are not releases" principle points to that release policy.

To add branching to a repository that already uses an earlier version of this
preset:

```bash
specify extension add git
specify preset update kafkade --dev ~/dev/kafkade/agentkit/presets/kafkade
```

Then update its `AGENTS.md` from `agents-sections.md`: replace the Git
paragraph in "Spec-Driven Workflow", and replace the repository's Git policy
with the "Git Policy" section. Until then the repository's stricter policy
wins (the constitution defers to `AGENTS.md`), and agents won't stage, stash,
branch, or push.

## Inspect and update

```bash
specify preset list
specify preset resolve spec-template
specify integration status
specify preset update kafkade --dev ~/dev/kafkade/agentkit/presets/kafkade
```

Local installs are copies, not links: run `preset update` after changing this
preset to refresh a repository's copy. It removes the old copy before adding
the new one, so an invalid preset leaves it removed; fix and rerun.
