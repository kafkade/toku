# Contributing to Toku

Thank you for your interest in Toku! Bug reports and feature ideas are welcome as issues.
Outside code isn't accepted yet: toku is AGPL-3.0-only, and kafkade doesn't have a rule for
taking in outside code that ships in the App Store ([why](https://github.com/kafkade/kafkade-core/blob/main/docs/licensing.md#what-it-costs)).

## Code of Conduct

Be respectful, constructive, and inclusive. We're building a tool for readers — let's treat each other well.

## How to Contribute

### Reporting Bugs

- Open an issue using the bug report template
- Include steps to reproduce, expected behavior, and actual behavior
- Include platform (Linux/macOS/Windows) and version information

### Suggesting Features

- Open an issue using the feature request template
- Describe the use case and how it aligns with Toku's local-first, no-social principles
- Note: features that require a server for core functionality will not be accepted

### Adding an Importer

- Request an importer with an issue; the `importer` label lists requested sources
- Each importer lives in `toku-import/` and implements the `ImportEngine` trait
- Importers must support: `--dry-run`, idempotent re-import via source IDs, and provenance tracking
- Include test fixtures (real or anonymized export files) in `tests/fixtures/`

### Pull Requests

1. Fork the repository
2. Create a feature branch (`git checkout -b feature/my-feature`)
3. Make your changes
4. Ensure all checks pass: `cargo fmt --all --check && cargo clippy --all-targets -- -D warnings && cargo test`
   (at the workspace root these cover the active crates, the workspace `default-members`; CI
   runs the same set). If you touched the CLI or a dormant crate, also run
   `cargo build -p toku-cli`.
5. Submit a pull request with a clear description

### Security Vulnerabilities

If you discover a security vulnerability, **do not open a public issue**. Instead, please use GitHub's private vulnerability reporting feature.

## Development Setup

```sh
# Clone the repo
git clone https://github.com/kafkade/toku.git
cd toku

# Build and test the active crates (the workspace default-members)
cargo build
cargo test

# The CLI is an unreleased developer tool: build it by name; use scratch libraries only
cargo run -p toku-cli -- --data-dir /tmp/toku-scratch --help

# Everything, including dormant crates (web, desktop, relay, files)
cargo build --workspace
```

### Web UI Development

The web interface lives in `crates/toku-web/` and uses Axum + maud for server-side
rendering. Start the dev server with `cargo run -p toku-cli -- serve` and visit
`http://localhost:3000`. All HTML is generated server-side — no JavaScript build step.

### FFI Development (macOS/iOS)

The `toku-ffi` crate (`crates/toku-ffi/`) provides C FFI bindings for the Swift layer.
After changing FFI functions, regenerate the C header with `cbindgen`. The Swift wrapper
lives in `toku-apple/TokuKit/`. FFI methods must run on the same thread that opened the
database handle.

### Windows Desktop (Tauri)

The Tauri v2 desktop app (`crates/toku-desktop/`) wraps the web UI. Build with
`cargo tauri build` from the `crates/toku-desktop/` directory.

## Architecture

See [AGENTS.md](AGENTS.md) for the full architecture overview, `docs/adr/` for Architecture Decision Records, and `toku-apple/` for the macOS/iOS Swift projects.

## License

toku is licensed [AGPL-3.0-only](LICENSE), following kafkade's
[licensing decision](https://github.com/kafkade/kafkade-core/blob/main/docs/licensing.md).
Outside code isn't accepted until there is a rule for it. The names and logos are covered by
[TRADEMARKS.md](TRADEMARKS.md).
