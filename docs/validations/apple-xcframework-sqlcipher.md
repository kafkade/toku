# Validation: Apple XCFramework and SQLCipher Linkage

**Status**: Validated (simulator + macOS); signed on-device run pending #261
**Date**: 2026-12-01
**Issue**: [#285](https://github.com/kafkade/toku/issues/285)
**Affects**: `toku-db` / `toku-ffi` features, `toku-apple` build plumbing, #262, #276

## Summary

| Question | Result |
| --- | --- |
| Does `toku-ffi` build as an XCFramework (iOS device, iOS simulator, macOS) for the iOS 26 / macOS 26 floor? | ✅ Yes — `toku-apple/build-xcframework.sh` |
| Does SQLCipher cross-compile for the Apple targets? | ✅ Yes — both backends build for all three slices |
| Which crypto backend? | **CommonCrypto** (Apple's Security framework) |
| Does an encrypted library open, reject the wrong key, and hold no plaintext on disk? | ✅ Yes — `toku-apple/FFISmoke` passes on macOS and the iOS 26.5 simulator |
| Is the system `libsqlite3` linkage in `project.yml` safe? | ❌ **No** — it silently disables SQLCipher; must be removed (now guarded at runtime) |

## Environment

Xcode 27.2 (iOS/macOS SDK 27.2), iOS 26.5 simulator (iPhone 17 Pro), Rust 1.96.0,
`rusqlite` 0.39 / `libsqlite3-sys` 0.37.0, Apple silicon host. Re-verified after the upgrade to
`rusqlite` 0.41 / `libsqlite3-sys` 0.39.1 (SQLCipher source now from `sqlcipher-src`): same
CommonCrypto selection, smoke test passes on macOS and the iOS simulator.

## Backend comparison

`libsqlite3-sys` with plain `bundled-sqlcipher` on an Apple target (and no `OPENSSL_DIR`)
compiles SQLCipher with `-DSQLCIPHER_CRYPTO_CC` and links `Security` + `CoreFoundation`.
`bundled-sqlcipher-vendored-openssl` builds OpenSSL from source instead.

| | CommonCrypto (`sqlcipher`) | Vendored OpenSSL (`sqlcipher-vendored-openssl`) |
| --- | --- | --- |
| Builds for `aarch64-apple-ios`, `-ios-sim`, `-darwin` | ✅ | ✅ |
| Clean release build per slice | ~22 s | ~40–45 s |
| `libtoku_ffi.a` size (iOS device) | 43.0 MB | 53.3 MB |
| SQLCipher provider symbol | `sqlcipher_cc_*` | `sqlcipher_openssl_*` (+ ~900 `EVP_*`) |
| Extra dependency to maintain / audit | none (OS-provided crypto) | OpenSSL release cadence and advisories |
| Export compliance | OS-provided encryption | bundled third-party encryption |

**Decision:** the Apple apps use **CommonCrypto**. `toku-db` now exposes:

- `sqlcipher` — keyed-open code + per-target backend (CommonCrypto on Apple, system `libcrypto`
  elsewhere). `toku-ffi/sqlcipher` passes this through.
- `sqlcipher-vendored-openssl` — the previous behavior (bundled OpenSSL), used by the CLI, web,
  sync-client, and the non-gating Linux CI job *SQLCipher feature (toku-db)*.

The vendored-OpenSSL variant also builds for Apple, so the "OpenSSL cross-compile hazard"
recorded in ADR-016 no longer applies to the Apple targets; it is simply unnecessary there.

## Finding: system `libsqlite3` silently disables SQLCipher

`toku-apple/project.yml` links `-lsqlite3` for both apps (its comment says "rusqlite needs system
libsqlite3"; it does not — rusqlite is bundled). Re-running the smoke test with
`.linkedLibrary("sqlite3")` added:

- the linker resolved every `sqlite3_*` call to `/usr/lib/libsqlite3.dylib`, so the bundled
  SQLCipher objects were never loaded;
- `toku_open_encrypted` returned OK, the database file began with `SQLite format 3` and contained
  the book title in plaintext, and both a wrong key and a plain `toku_open` succeeded.

**Fixes:**

1. `toku-db` `apply_key` now requires `PRAGMA cipher_version` to report SQLCipher before keying;
   otherwise the open fails with *"SQLCipher is not active (another SQLite library was linked);
   refusing to open without encryption"*. Re-running the clash scenario now fails loudly.
2. #262 must drop `-lsqlite3` from `project.yml` and link `Security` + `CoreFoundation` instead.

`crypt_migrate` (`sqlcipher_export()`) was already safe: plain SQLite has no such function.

## Reproduce

> **Update (#262):** the single app target now consumes the XCFramework through
> TokuKit, `-lsqlite3` is gone from `project.yml`, and the FFISmoke check moved into
> TokuKit's tests (`EncryptedLibraryTests`), which CI runs on macOS and the iOS
> Simulator via the `Toku` scheme. The steps below record the original spike.

```sh
cd toku-apple
./build-xcframework.sh                     # release, features "sqlcipher"
cd FFISmoke
swift test                                 # macOS
xcodebuild test -scheme FFISmoke-Package \
  -destination 'platform=iOS Simulator,name=iPhone 17 Pro'
xcodebuild build-for-testing -scheme FFISmoke-Package \
  -destination 'generic/platform=iOS' CODE_SIGNING_ALLOWED=NO   # device slice links
```

Results on 2026-12-01: macOS ✔, iOS 26.5 simulator ✔, iOS device build ✔ (unsigned), zero
linker warnings. `cargo test -p toku-db` passes with both `sqlcipher` (CommonCrypto on macOS)
and `sqlcipher-vendored-openssl`.

## CI plan (#262 / #276)

- Replace the *Apple build* job's `build-ffi.sh` + `LIBRARY_SEARCH_PATHS` with
  `build-xcframework.sh`, and consume the XCFramework from TokuKit as a `binaryTarget` (module
  name stays `CTokuFFI`, so Swift imports do not change).
- Run `FFISmoke` on macOS and an iOS simulator in that job; build the shipped configuration
  (`FEATURES=sqlcipher`) so a regression in SQLCipher linkage fails CI.
- Keep the `Validate` aggregate name stable; renaming child jobs needs no change in
  `kafkade/github-infra`.
- The macOS slice is arm64 only (owner's Mac). Add `x86_64-apple-darwin` with `lipo` only if
  an Intel Mac must run the app.

## Dependency note

`libsqlite3-sys` 0.39.1 pins `sqlcipher-src` 419.0.6, which carries RUSTSEC-2026-0502 (a C SQLite
CVE). The fix (`sqlcipher-src` 420 via `libsqlite3-sys` 0.40 / rusqlite ≥ 0.42) is blocked on
refinery supporting rusqlite ≥ 0.42, so the advisory is ignored for now and tracked in #291, which
must close before the encrypted Apple build ships.

**Update 2026-12-26**: fixed. toku moved from refinery to kafkade-core's migration runner
(specs/003-licence-migration-runner), which allows rusqlite 0.44: `libsqlite3-sys` 0.41 pins
`sqlcipher-src` 421.0.0 (SQLCipher 4.21.0 on SQLite 3.54.1), which is patched. The ignore is gone
from `deny.toml` and `.cargo/audit.toml`.

## Pending

- Signed, sandboxed run on the owner's iPhone and Mac — needs the Apple Developer setup (#261)
  and the app target (#262).

## Notes

- One clean build in a fresh target directory failed with corrupt proc-macro dylibs
  ("mis-aligned LINKEDIT string pool"). It did not reproduce after deleting the directory,
  including with `MACOSX_DEPLOYMENT_TARGET=26.0` set; treat as a transient local artifact.
