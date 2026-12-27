# [PROJECT_NAME] Constitution

This constitution adopts the repository's agent instructions instead of
restating them, so the project has one source of principles. Agents load
`AGENTS.md` in every session; Spec Kit phases read this file and follow it
there.

## Core Principles

### I. AGENTS.md governs

`AGENTS.md` is authoritative. The sections listed under "Principle sections"
below are this project's non-negotiable principles. Read `AGENTS.md` in full
before any Spec Kit phase. Where a Spec Kit template or command conflicts with
it, `AGENTS.md` wins; note the conflict in the artifact.

### II. Product truth and scope

[PRODUCT_TRUTH]
<!-- Example: `PRODUCT.md` describes current product truth. `docs/release-alpha.md` is the scope source of truth; every spec cites its requirement IDs (R-NN functional, N-NN non-functional) or explains why none apply. -->

### III. Maintainer approval gates

Each phase (specify, plan, tasks, implement) needs the maintainer's explicit
approval before the next begins. Agents never record an approval the
maintainer didn't give, and a recommendation is not a decision. Accepting a
plan doesn't authorize implementation unless the maintainer says so.

### IV. Evidence over claims

A requirement is met only when a named check demonstrates it. Record the
exact command or procedure and its result; mark anything that needs hardware,
credentials, or maintainer access as blocked rather than passed.

### V. Git and tracker boundaries

Follow the Git policy in `AGENTS.md`. Unless it says otherwise, agents never
create a commit: they stage their work and propose a commit message and
`git commit` command, and the maintainer decides whether to run it. Agents
may create and switch branches, stash, pull with `--ff-only`, and push
feature branches, but never rewrite history, force, discard uncommitted work,
or create pull requests, issues, or milestones without explicit
authorization.

### VI. Specs are not releases

Implementing a spec adds `Unreleased` changelog entries; it doesn't bump a
version, tag, or publish. The maintainer cuts releases, following the release
policy in `AGENTS.md`.

## Principle sections

[PRINCIPLE_SECTIONS]
<!-- List the AGENTS.md headings that are principles, one per line, e.g. "Product Constraints", "Architecture Boundaries", "Security and Data Boundaries", "Implementation and Quality", "Git, CI, and Release Policies". -->

## Governance

Amend principles in `AGENTS.md` through the normal review process, not here.
Change this file only when the list of principle sections or the product
truth documents change, and bump its version: MINOR when a section is added
or removed, PATCH for wording.

**Version**: [CONSTITUTION_VERSION] | **Ratified**: [RATIFICATION_DATE] | **Last Amended**: [LAST_AMENDED_DATE]
