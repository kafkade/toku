<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="brand/assets/toku-lockup-horizontal-night.svg">
    <img alt="Toku" src="brand/assets/toku-lockup-horizontal-paper.svg" width="300">
  </picture>
</h1>

**A private, offline-first personal book manager.**

Track what you read. Own your data. No accounts. No social features. No cloud dependency.

> **Your data is yours.** Your library lives on your devices: no toku account, no toku
> servers, nothing for us to see or sell. If you turn on sync, it travels end-to-end
> encrypted through your own iCloud, so only your devices can read it. We will never sell or
> share your data. Looking up a book sends only its ISBN or title to Open Library.

Toku combines the metadata depth of [Calibre](https://calibre-ebook.com/), the reading
tracking of [Goodreads](https://www.goodreads.com/), and the analytics of
[StoryGraph](https://www.thestorygraph.com/) — in a native app for iPhone and Mac that
keeps everything on your devices. The iPhone + Mac alpha is in progress
([docs/release-alpha.md](docs/release-alpha.md)).

The CLI is kept as an unreleased developer tool. Use it only on scratch libraries, never on
the app's library:

```sh
toku add --isbn 9780441013593          # Add a book by ISBN
toku add --title "Dune" -T sci-fi      # Add with tags
toku import goodreads ~/export.csv     # Import your Goodreads library
toku reading start "Dune" --page 1     # Start tracking progress
toku reading update "Dune" --page 145  # Log where you are
toku reading finish "Dune" --rating 5  # Done — rate it
toku stats --year 2025                 # See your reading stats
toku browse                            # Interactive TUI browser
```

> **Status**: Active development (v0.4.0) — full-featured CLI, web dashboard, OPDS
> catalog server, optional end-to-end-encrypted multi-device sync, ebook file
> management, and native macOS/iOS/Windows apps. Phases 0–7 complete.
> See the [platform support matrix](#platform-support) for what's production-ready
> vs. in beta vs. planned.
>
> **Direction**: toku is re-baselined to an iPhone + Mac first app. The current
> target is a personal alpha — see [docs/release-alpha.md](docs/release-alpha.md)
> and [ADR-017](docs/adr/017-iphone-mac-first-product-direction.md). The CLI is
> kept as an unreleased developer tool; the web dashboard, OPDS, sync relay, and
> Windows and watchOS apps are dormant until revived.

---

## Why "Toku"?

**Toku** (読く) comes from the Japanese kanji **読** — meaning _to read_.

The name is also a nod to **積ん読 (tsundoku)** — a Japanese word with no English
equivalent that describes the act of acquiring books and letting them pile up unread.
It's not a criticism; it's a shared, self-aware feeling every reader knows. You buy
faster than you read. The stack grows. You love every unread spine on the shelf anyway.

Toku is the tool for the reader who wants to see the full picture: what they've read,
what they're reading, and — yes — everything they've been meaning to get to. It tracks
your progress without judgment, keeps your data private, and never asks you to share,
follow, or perform your reading for an audience.

The name captures both the act of reading and the honest relationship readers have with
their ever-growing libraries.

---

## Principles

- **Your data, your machine.** Everything lives in a local SQLite database. No accounts,
  no servers, no cloud required. Back it up however you like.
- **No social features.** No friends, followers, feeds, or book clubs. Reading is private.
  Your library is for you.
- **Import everything.** Bring your Goodreads, Calibre, or StoryGraph history. Years of
  reading data should transfer in seconds.
- **iPhone + Mac first.** A native SwiftUI app for iPhone and macOS on a shared Rust core.
  The CLI is kept as an unreleased developer tool; the web dashboard and Windows app are
  built on the same core and are dormant until revived ([ADR-017](docs/adr/017-iphone-mac-first-product-direction.md)).
- **Open source.** AGPL-3.0-only. Issues are welcome; outside code isn't accepted yet
  ([why](https://github.com/kafkade/kafkade-core/blob/main/docs/licensing.md#what-it-costs)).

## Features

- 📖 Add books manually, by ISBN, or by Open Library search
- 📊 Reading progress tracking (pages, percentage, chapters, audiobook time)
- 🏷️ Tags for organizing your library (imported Goodreads shelves become tags)
- 📈 Reading statistics and analytics (pace, format breakdown, yearly filtering)
- 📥 Import from Goodreads CSV, Calibre, and StoryGraph (with dry-run, dedup, and tag preservation)
- 📤 Export to CSV, JSON, Markdown, and canonical backup (ZIP)
- 🔍 Full-text search across your entire library (titles, authors, descriptions)
- 🖥️ Interactive TUI browser with split-pane layout, filters, and live detail view
- 🔄 Bulk operations for tagging, status changes, and deletions across filtered sets
- 📚 Ebook file management — associate `.epub`/`.pdf`/`.mobi`/`.azw3` files with books
  (`toku file add`), verify integrity by SHA-256 (`toku file verify`), report disk usage
  (`toku file usage`), organize files into a managed library by a path template
  (`toku file organize`), and convert formats via Calibre's `ebook-convert` (`toku convert`)
- 🌐 Web dashboard (`toku serve`) with statistics, import wizard, library views, and dark mode
  — loopback-only by default, or run authenticated for network access
  ([hosted mode & auth](docs/web-auth.md))
- 📚 OPDS catalog server (`toku opds serve`) so e-readers (KOReader, Moon+ Reader, etc.) can
  browse and download your associated ebook files over the local network — optional HTTP Basic auth
- 🍎 macOS app (SwiftUI) with sidebar navigation, sortable table/grid views, and Swift Charts
- 📱 iOS app (iPhone + iPad) with cover grid, barcode scanner, and reading progress updates
- 🪟 Windows desktop app (Tauri v2) wrapping the web UI in a native window with system tray
- 🔄 Optional multi-device sync via a self-hostable relay server
  ([deployment guide](docs/sync-server.md)) with end-to-end encryption
- 🔑 Account Secret Key + printable Emergency Kit for zero-knowledge sync
  ([recovery guide](docs/recovery.md))

## Platform support

Toku ships several interfaces built on the same Rust core library. Not all are at the same
maturity level. Dormant surfaces stay in the repository but are not released or part of the
gating CI (see each crate's `DORMANT.md`):

| Platform | Status | Notes |
|---|---|---|
| **CLI** (`toku`) | 🛠️ Developer tool | Unreleased (no binaries, not on crates.io); build with `cargo build -p toku-cli`; scratch libraries only ([DEVTOOL.md](crates/toku-cli/DEVTOOL.md), [ADR-017](docs/adr/017-iphone-mac-first-product-direction.md)). |
| **Web dashboard** (`toku serve`) | 💤 Dormant | Statistics, import wizard, library views, dark mode. Loopback-only by default; [hosted mode & auth](docs/web-auth.md) for network access. |
| **OPDS catalog** (`toku opds serve`) | 💤 Dormant | Serves associated ebook files to e-reader apps over the local network. |
| **Sync relay** (`toku-sync`) | 💤 Dormant | Optional, self-hostable, end-to-end encrypted. See the [self-hosting guide](docs/self-hosting.md). |
| **macOS app** (SwiftUI) | 🚧 Alpha in progress | Primary platform; see [docs/release-alpha.md](docs/release-alpha.md). |
| **iOS app** (iPhone) | 🚧 Alpha in progress | Primary platform; see [docs/release-alpha.md](docs/release-alpha.md). |
| **Ebook file management** (`toku-files`) | 💤 Dormant | File association, integrity checks, organization, conversion. |
| **Windows desktop** (Tauri v2) | 💤 Dormant | Wraps the web UI in a native window with system tray. |
| **watchOS app** | 💤 Dormant | Not yet shipped — tracked in [#178](https://github.com/kafkade/toku/issues/178). |

## Documentation

- [Self-hosting the sync server](docs/self-hosting.md) — overview and quick start
- [Sync server deployment guide](docs/sync-server.md) — full Docker/reverse-proxy reference
- [Web dashboard hosted mode & authentication](docs/web-auth.md)
- [Account recovery: Secret Key & Emergency Kit](docs/recovery.md)
- [Self-hosting threat model](docs/security/self-host-threat-model.md) — security & privacy analysis
- [Brand guidelines](brand/brand-guidelines.md) — logo, app icons, colours, and lockups

## Tech Stack

- **Language**: Rust
- **Database**: SQLite with FTS5
- **CLI**: clap v4
- **Web**: Axum + maud (server-side rendered HTML with inline SVG charts)
- **Sync**: self-hostable relay server with end-to-end encryption (zero-knowledge)
- **Desktop**: Tauri v2 (Windows)
- **Mobile/macOS**: SwiftUI via Rust FFI (`toku-ffi` crate)
- **Architecture**: Cargo workspace with 12 crates — core, database, metadata, import,
  export, files, CLI, FFI, web, desktop, and the sync server and client

## License

[AGPL-3.0-only](LICENSE). Anyone who distributes a changed version must offer its source.
The names and logos aren't part of the licence; see [TRADEMARKS.md](TRADEMARKS.md). Versions
released before the change stay available under MIT.

## Acknowledgments

- Book metadata and cover images from [Open Library](https://openlibrary.org) by the
  [Internet Archive](https://archive.org). The Open Library responses recorded in the tests
  are its catalogue data.
- The brand fonts in `brand/fonts/`, IBM Plex and Space Grotesk, are under the SIL Open Font
  License 1.1.

---

_Built by [kafkade](https://github.com/kafkade)._
