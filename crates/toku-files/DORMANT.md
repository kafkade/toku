# toku-files — dormant

Ebook file management (association, SHA-256 integrity, disk organization, format conversion) is **out of scope for the iPhone + Mac alpha** and kept in the repository dormant
([`docs/release-alpha.md`](../../docs/release-alpha.md), "Existing out-of-scope code";
[ADR-017](../../docs/adr/017-iphone-mac-first-product-direction.md)).

- Not released: `publish = false`; no release artifacts.
- Not in the workspace `default-members` or the gating CI (`Validate`). It still compiles in
  the non-gating *CLI and dormant crates* job, because the CLI developer tool and `toku-web`
  depend on it.

Do not add features here. Reviving it needs an explicit scope decision in `docs/release-alpha.md`
(or a later release scope), then restoring what the list above turns off. If it stays unused, it
may be removed later.
