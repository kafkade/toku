# Dormant workflows

GitHub Actions only loads workflows from `.github/workflows/`. The files here are kept for
reference and **cannot run**: not on a tag push, not by manual dispatch.

| Workflow | What it did | Why it is dormant |
|---|---|---|
| `release.yml` | On a `v*` tag or dispatch: built `toku` CLI binaries for five targets, created a GitHub release, and could publish every crate to crates.io | The CLI is an unreleased developer tool (OD-1) |
| `docker.yml` | On a `v*` tag or dispatch: built and pushed the `toku-sync` relay image to GHCR | The self-hosted relay is dormant |

This is the release cutoff required before the alpha tag ([`docs/release-alpha.md`](../../docs/release-alpha.md),
"Existing out-of-scope code"; #263, gate #281). Consequences:

- Pushing a `v*` tag no longer publishes CLI binaries, crates, or relay images. It still
  starts `testflight.yml`, which is a no-op until its signing secrets exist (#280, #297).
  Alpha builds reach the owner through TestFlight.
- Automated crates.io publishing of the library crates is suspended. Reviving it needs a
  separately approved, dependency-closed allowlist of crates to publish — not this workflow
  minus `toku-cli`. Dormant crates and the CLI have `publish = false`.

To revive a workflow, move it back to `.github/workflows/` in a PR that records the scope
decision.
