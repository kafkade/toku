{CORE_TEMPLATE}
## Traceability *(mandatory)*

- **Release requirements**: [R-NN, N-NN from the release contract, or "None" with the reason]
- **Issue**: [#NNN]
- **Related ADRs**: [links, or "None"]

## Current behavior and evidence *(mandatory)*

<!--
  Describe what the code does today, from the code and tests, with links.
  Label anything unverified. These are facts, not requirements.
-->

| Surface | Current behavior | Source |
| --- | --- | --- |
| [screen, module, or command] | [what happens now] | [file or test link] |

## Data, security, and recovery *(mandatory)*

<!--
  Answer each item. Write "Unchanged" with a one-line reason when it doesn't
  apply. Never use real user data or secrets in examples.
-->

- **Persisted data and migrations**: [new or changed data, formats, versions; how existing data is preserved]
- **Encryption, keys, and secrets**: [what is protected, where keys live, failure behavior; no silent plaintext fallback]
- **Interruption and recovery**: [what happens on termination, suspension, or failure mid-operation; how the user recovers]
- **Privacy**: [what may appear in logs, notifications, exports, or network requests]

## Out of scope

- [Explicitly excluded behavior, to stop scope creep]

## Decisions

<!--
  One entry per open choice. Give options and trade-offs, and a
  recommendation. Only the maintainer chooses; record the choice and date.
-->

### D1: [Decision title]

- **Options**: [A: …; B: …]
- **Recommendation**: [option and why]
- **Status**: Open

## Approval

<!--
  Only the maintainer approves. Add a row only when the maintainer states the
  approval in the session, then update **Status** at the top
  (Draft → Accepted → Implemented). Accepting a spec doesn't authorize
  planning or implementation.
-->

| Date | Gate | Decision |
| --- | --- | --- |
