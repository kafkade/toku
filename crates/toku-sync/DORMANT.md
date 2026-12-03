# toku-sync — dormant

The self-hostable sync relay server (and its Docker image) is **out of scope for the iPhone + Mac alpha** and kept in the repository dormant
([`docs/release-alpha.md`](../../docs/release-alpha.md), "Existing out-of-scope code";
[ADR-017](../../docs/adr/017-iphone-mac-first-product-direction.md)).

- Not released: `publish = false`; no release artifacts. The Docker image workflow is dormant
  (`.github/dormant-workflows/docker.yml`).
- Not in the workspace `default-members` or the gating CI (`Validate`). It is type-checked
  (`cargo check -p toku-sync`) in the non-gating *CLI and dormant crates* job.
- The alpha syncs through CloudKit (#275), not this relay. The client crate
  (`toku-sync-client`) stays active.

Do not add features here. Reviving it needs an explicit scope decision in `docs/release-alpha.md`
(or a later release scope), then restoring what the list above turns off. If it stays unused, it
may be removed later.
