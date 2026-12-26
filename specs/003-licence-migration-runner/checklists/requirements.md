# Specification Quality Checklist: The common licence, then kafkade-core's migration runner

**Purpose**: Validate specification completeness and quality before proceeding to planning
**Created**: 2026-12-26
**Feature**: [spec.md](../spec.md)

## Content Quality

- [x] No implementation details (languages, frameworks, APIs)
- [x] Focused on user value and business needs
- [x] Written for non-technical stakeholders
- [x] All mandatory sections completed

## Requirement Completeness

- [x] No [NEEDS CLARIFICATION] markers remain
- [x] Requirements are testable and unambiguous
- [x] Success criteria are measurable
- [x] Success criteria are technology-agnostic (no implementation details)
- [x] All acceptance scenarios are defined
- [x] Edge cases are identified
- [x] Scope is clearly bounded
- [x] Dependencies and assumptions identified

## Feature Readiness

- [x] All functional requirements have clear acceptance criteria
- [x] User scenarios cover primary flows
- [x] Feature meets measurable outcomes defined in Success Criteria
- [x] No implementation details leak into specification

## Notes

- The subject of this spec is a licence and a dependency swap, so it names the files, packages and tools that change
  (`LICENSE`, `deny.toml`, `refinery`, the SQLite library), as kafkade-core spec 003 does. It doesn't choose how the
  code is written: the runner's design, the carry-over code and the test layout are left to the plan and to
  kafkade-core's contract.
- Success criteria name `refinery` and the SQLite library version because removing one and moving the other are the
  outcomes kafkade-core requires (its SC-003 and SC-004).
- Two decisions, D1 (how `sqlcipher-src`'s `blessing` and `WTFPL` terms are allowed) and D2 (where the licence
  check runs), are recorded in the spec's Decisions section with recommendations, as the template asks. The maintainer accepted both recommendations on 2026-12-26. They weren't
  clarification markers.
- One unverified behaviour is labelled in Edge Cases for planning: whether an older build leaves an empty `refinery`
  history table behind when it fails on a carried-over library.
