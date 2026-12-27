{CORE_TEMPLATE}
## Completion rules

- Tick a task only after its check passes, and note the evidence on the task
  line, for example `- [x] T012 … (verified: cargo test -p core passed)`.
- If the implementation contradicts the plan, stop and propose a revision for
  the plan's "Revisions" section instead of changing the design silently.
- Follow the repository's Git policy. Never commit: when a phase of tasks is
  done, stage it and propose a commit as `/speckit-git-commit` describes.

## Phase N+1: Verification and documentation

- [ ] TV01 Fill the plan's Verification table with each command, result, and evidence
- [ ] TV02 Update directly related documentation and the changelog's Unreleased section
- [ ] TV03 Update the release contract or issue checklists only as far as the evidence supports
