# kafkade Spec Kit preset

A [Spec Kit](https://github.com/github/spec-kit) preset that applies kafkade
conventions on top of Spec Kit's standard spec → plan → tasks → implement
workflow. It changes templates only; Spec Kit's commands, scripts, and
numbering are unchanged, so upgrades keep flowing through.

## What it changes

| Artifact | Strategy | Change |
| --- | --- | --- |
| `constitution-template` | replace | The constitution adopts `AGENTS.md` instead of restating it, and adds approval gates, evidence over claims, Git/tracker boundaries, and "specs are not releases". |
| `spec-template` | append | Traceability (release requirement IDs, issue, ADRs), current behavior with evidence, data/security/recovery, out of scope, decisions with recommendations, and an approval log. |
| `plan-template` | append | ADRs, data/security/recovery design, a verification matrix (criterion → command → result → evidence), revisions, and an approval log. |
| `tasks-template` | append | Tick a task only with evidence, and closing verification and documentation tasks. |

It deliberately doesn't install Spec Kit's Git extension: kafkade agents
never create branches or commits.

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
  --preset ~/dev/kafkade/agentkit/presets/kafkade
```

`--preset` at init time also seeds `.specify/memory/constitution.md` from this
preset's template. Fill its placeholders (product-truth documents and the
`AGENTS.md` principle sections) with `/speckit-constitution` or by hand.

The Claude integration writes skills to `.claude/skills/`, which both Claude
Code and Copilot CLI read, so one copy serves both agents.

Then add the "Spec-Driven Workflow" and "Specs and releases" sections from
[`agents-sections.md`](agents-sections.md) to the repository's `AGENTS.md`,
replacing its placeholders. That file is the shared wording; each repository's
`AGENTS.md` holds its adapted copy and stays authoritative. The constitution's
"Specs are not releases" principle points to that release policy.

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
