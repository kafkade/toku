# Product

<!-- impeccable:product-schema 1 -->

## Platform

adaptive

Native SwiftUI apps for iPhone and Mac (`toku-apple/`) are the primary
interface, on one Rust core. The CLI/TUI is an unreleased developer tool; the
Apple Watch and Windows apps and the web dashboard (`toku serve`) are dormant.

## Users

Serious readers who keep a personal library: they buy faster than they read,
track what they're reading, and want years of reading history in one place they
own. Private by default; reading is not performed for an audience.

## Product Purpose

toku is a private, offline-first personal book manager. It combines Calibre's
metadata depth and ebook file management with Goodreads/StoryGraph-style
reading tracking and statistics, without accounts, social features, or a
required cloud. Success: the reader sees the whole picture of what they've
read, what they're reading, and everything they mean to get to.

## Positioning

The full library and the reading life in one local tool: metadata, ebook files
(verify, organise, convert), progress across formats (pages, percentage,
chapters, audiobook time), ratings, and analytics, with imports from Goodreads,
Calibre, and StoryGraph. Optional end-to-end-encrypted multi-device sync.

## Operating Context

Logging progress on the phone or watch while reading; managing and organising
the library and files on the Mac, the web dashboard, or the CLI; yearly
reading statistics; OPDS catalog for reading apps.

## Capabilities and Constraints

See `README.md`, `ROADMAP.md`, and `docs/release-alpha.md` (current scope). iPhone + Mac first; AGPL-3.0-only, with the names policy in `TRADEMARKS.md`.

## Brand Commitments

- The wordmark and app display name are lowercase: **toku** (prose in existing docs uses "Toku").
- Mark: a typeset pilcrow (¶) with the ember dot inset in its bowl, on havana `#40200D`; see `brand/brand-guidelines.md`.
- The name comes from 読 ("to read") and nods to 積ん読 (tsundoku), letting
  unread books pile up, without judgment.
- toku is a kafkade app (kafkade.com) and shares the kafkade app system used by
  brega (`kafkade/brega` `brand/brand-guidelines.md`): Flexoki palette, flat
  bold mark of one or two shapes on the superellipse tile, the ember dot
  (`#AF3029` light / `#D14D41` dark) as the family signature, consistent
  stroke weight and grid, Space Grotesk SemiBold lowercase wordmark, IBM Plex
  for text. Each app owns one signature colour; brega owns signal yellow
  `#D0A215`, so toku must not use it.
- Japanese origin may appear in a few options, rendered abstractly.
- Rejected across kafkade marks: cartoonish or puffy rendering, literal
  category clichés, ornament, mountains/outdoor themes.

## Evidence on Hand

- No user counts, testimonials, or ratings exist; do not fabricate them.

## Product Principles

1. Your data, your machine. Your data is yours: it lives on your devices (no toku account or
   servers), sync is opt-in and end-to-end encrypted so only your devices can read it, and it
   is never sold or shared. The only things that leave a device without sync are an ISBN or
   search text sent to Open Library for a lookup or cover. Claims about security must match
   what ships (see `docs/release-alpha.md` N-10). Encryption at rest becomes always on when toku
   adopts kafkade-core's shared storage (ADR-020, #276).
2. No social features; reading is private.
3. Import everything; years of history should move in seconds.
4. Track without judgment, including the unread pile.
5. iPhone + Mac first; every surface shares the same Rust core (ADR-017).
