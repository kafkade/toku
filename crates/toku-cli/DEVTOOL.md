# toku-cli — unreleased developer tool

The CLI (including the TUI) is **not part of the iPhone + Mac alpha**. It is kept building as a
developer tool ([`docs/release-alpha.md`](../../docs/release-alpha.md), OD-1;
[ADR-017](../../docs/adr/017-iphone-mac-first-product-direction.md)):

- **Not released:** `publish = false`, no release binaries, no crates.io package. The release
  workflow is dormant (`.github/dormant-workflows/`).
- **Not in default builds:** outside the workspace `default-members`; build it by name with
  `cargo build -p toku-cli`. CI builds it in the non-gating *CLI and dormant crates* job, which
  is not part of the `Validate` gate. Building it compiles the dormant `toku-web` and
  `toku-files` crates transitively; that does not bring them back into scope.

## Use scratch libraries only

The CLI opens `<data-dir>/toku.db` with **create-and-migrate** semantics (default data dir:
`TOKU_DATA_DIR`, else the platform data directory — on macOS
`~/Library/Application Support/com.kafkade.toku/`, outside the app's sandbox container). The app
keeps its library in `library.db` inside its container, so pointing `--data-dir` at the app's
folder creates or migrates a **separate** `toku.db`; it never opens the app's library. Never point
the CLI at the app's live library.

Use it on CLI-owned scratch libraries, for example:

```bash
cargo run -p toku-cli -- --data-dir /tmp/toku-scratch import goodreads ~/Downloads/goodreads.csv
cargo run -p toku-cli -- --data-dir /tmp/toku-scratch stats
```

`toku reading start|finish|hold|abandon|resume|update` follow the same reading rules as the app
(state machine, sessions, dates). `toku add --status`, `toku edit --status`, and bulk status
changes are developer repair overrides, not reading workflows: they set the status without the
state machine (`toku add --status reading` also opens a reading session).

Read-only inspection of the app's library, if needed, is separate future work (explicit path,
read-only open, no migrations, plaintext libraries only).
