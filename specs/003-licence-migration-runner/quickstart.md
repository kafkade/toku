# Quickstart: validating the licence change and the runner adoption

> **Revised 2026-12-26**: the carry-over of `refinery`-made databases described here was removed on the maintainer's
> order, because no kafkade app has real-world data. Such a file is now refused unchanged; see
> [the plan's revision](plan.md#2026-12-26-the-carry-over-removed).

Run from the repository root. Each step lists what it proves; the plan's [verification table](plan.md#verification-mandatory)
records the results.

## User Story 1: the licence (its own pull request)

1. Every package's licence:

   ```sh
   cargo metadata --no-deps --format-version 1 | jq -r '.packages[] | "\(.name) \(.license)"'
   diff LICENSE ../kafkade-core/LICENSE
   ```

   Expect all 12 packages on `AGPL-3.0-only`, and no difference from kafkade-core's licence text.

2. The licence check on what the app ships, as CI runs it:

   ```sh
   cargo deny --manifest-path crates/toku-ffi/Cargo.toml --locked check advisories licenses
   ```

   Expect `advisories ok, licenses ok`. Then remove the `sqlcipher-src` exception from `deny.toml`, run it again, and
   expect it to fail naming `sqlcipher-src`, `blessing` and `WTFPL`. Restore the exception.

3. No current document still says MIT:

   ```sh
   grep -rn -w 'MIT' README.md CONTRIBUTING.md AGENTS.md PRODUCT.md brand/brand-guidelines.md ROADMAP.md CHANGELOG.md \
     crates/toku-sync/Dockerfile
   ```

   Expect only the roadmap's replaced decision (marked as such) and the changelog's note about earlier releases.

4. The fixture change:

   ```sh
   cargo test -p toku-meta
   ```

   Expect a pass with the author record's `bio` removed.

5. Markdown and the usual checks: `npx markdownlint-cli2 "**/*.md"`, `cargo fmt --all --check`, and the active
   packages' `cargo clippy` and `cargo test` as in `.github/workflows/validate.yml`.

## User Story 2: the runner (after kafkade-core v0.1.0, and after User Story 1 merges)

1. Dependencies:

   ```sh
   cargo tree -i refinery --workspace --all-features
   cargo tree -i rusqlite --workspace --all-features
   cargo tree -i sqlcipher-src -p toku-db --features sqlcipher
   ```

   Expect `refinery` not found, `rusqlite` only at 0.44.x, and `sqlcipher-src` at 421.0.0 or later.

2. Advisories, licences and sources, with the RUSTSEC-2026-0502 ignore removed:

   ```sh
   cargo deny --manifest-path crates/toku-ffi/Cargo.toml --locked check advisories licenses sources
   ```

   Expect all checks ok. The whole-lockfile `cargo audit` runs in the weekly `audit.yml`; run it by hand on that
   workflow after the change merges, and expect no RUSTSEC-2026-0502.

3. Library migrations, carry-over and fingerprints, plain and encrypted:

   ```sh
   cargo test -p toku-db
   cargo test -p toku-db --features sqlcipher-vendored-openssl
   cargo test -p toku-ffi -p toku-export
   ```

   Expect the existing suites to pass, including the older-step tests on `migrate_to` and the backup tests that read
   earlier formats, plus the new carry-over, refusal, two-opener, encrypt and decrypt, library-check and fingerprint
   tests ([data model](data-model.md#a-librarys-state-on-open)).

4. The fingerprint guard: add one space to `crates/toku-db/migrations/V1__initial_schema.sql`, run
   `cargo test -p toku-db --test migration_runner`, expect a failure naming step 1, then undo the edit. Repeat with
   `crates/toku-sync/migrations/V1__initial_schema.sql` and `cargo test -p toku-sync --test migrations`.

5. The relay's set (CI only type-checks it), and the CLI's encrypted build (CI's non-gating job builds it without
   SQLCipher):

   ```sh
   cargo test -p toku-sync
   cargo build -p toku-cli --features sqlcipher
   ```

6. The app: rebuild the XCFramework, then run TokuKit's tests and the app's `LegacyLibraryMigrationTests`, which use
   the library check end to end (run `xcodegen generate` in `toku-apple/` first):

   ```sh
   toku-apple/build-xcframework.sh
   (cd toku-apple/TokuKit && swift test)
   (cd toku-apple && xcodebuild -project Toku.xcodeproj -scheme Toku -configuration Debug test \
     -destination 'platform=macOS' -only-testing:TokuTests/LegacyLibraryMigrationTests \
     CODE_SIGN_IDENTITY=- CODE_SIGN_STYLE=Manual DEVELOPMENT_TEAM= \
     TOKU_MACOS_ENTITLEMENTS=App/Toku-macOS-AdHoc.entitlements)
   ```

7. Everything CI runs for a pull request: the `Validate` gate, including the Apple jobs, and, recorded separately, the
   *SQLCipher feature (toku-db)* job, which runs on the pull request but isn't part of `Validate`.
