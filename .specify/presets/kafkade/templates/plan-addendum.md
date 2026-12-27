{CORE_TEMPLATE}
## Architecture decisions

<!--
  Draft an ADR (status Proposed) in the repository's existing ADR style for
  each lasting trade-off. Link it here. ADRs are accepted with the plan only
  if the maintainer says so.
-->

- [ADR link and one-line decision, or "None"]

## Data, security, and recovery design *(mandatory)*

<!--
  How the design meets the spec's "Data, security, and recovery" section.
  Write "Unchanged" with a reason for any item that doesn't apply.
-->

- **Migrations and compatibility**: [schema/format versions, upgrade path, rollback or retry]
- **Failure and interruption handling**: [each boundary, and the state left behind]
- **Security boundaries**: [keys, secrets, encryption, what crosses process or language boundaries]
- **Unchanged guarantees**: [what this change must not affect]

## Verification *(mandatory)*

<!--
  One row per functional requirement (FR) and success criterion (SC). Fill
  Command during planning; fill Result and Evidence during implementation.
  Use "Blocked: reason" rather than claiming a pass.
-->

| Criterion | Command or procedure | Result | Evidence |
| --- | --- | --- | --- |
| FR-001 | [exact command, test name, or manual step] | Pending | |

## Revisions

<!-- Append approved changes to the plan here instead of rewriting it. -->

## Approval

<!--
  Only the maintainer approves. Implementation needs its own explicit
  authorization, recorded as a separate row.
-->

| Date | Gate | Decision |
| --- | --- | --- |
