# TokuWatchComplication — dormant

The watchOS sources in this folder is **out of scope for the iPhone + Mac alpha** and kept in the repository dormant
([`docs/release-alpha.md`](../../docs/release-alpha.md), "Existing out-of-scope code";
[ADR-017](../../docs/adr/017-iphone-mac-first-product-direction.md)).

- Not part of the generated Xcode project (`toku-apple/project.yml`) or CI; the XCFramework
  has no watchOS slices and `TokuKit` does not declare watchOS.
- Reviving watchOS is tracked in #178; see "Dormant: watchOS" in
  [`toku-apple/README.md`](../README.md).

Do not add features here. Reviving it needs an explicit scope decision in `docs/release-alpha.md`
(or a later release scope), then restoring what the list above turns off. If it stays unused, it
may be removed later.
