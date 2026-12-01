#!/usr/bin/env bash
#
# Build toku-ffi as an XCFramework (iOS device, iOS simulator, macOS) with
# SQLCipher at-rest encryption support backed by Apple's CommonCrypto.
#
# Output: toku-apple/build/TokuFFI.xcframework (git-ignored). Each slice ships
# the generated `toku.h` plus a module map exposing it to Swift as `CTokuFFI`.
# Consumers must link the Security and CoreFoundation frameworks (CommonCrypto).
#
# Usage:
#   ./build-xcframework.sh                 # release, features "sqlcipher"
#   PROFILE=debug ./build-xcframework.sh
#   FEATURES="" ./build-xcframework.sh     # standard SQLite, no SQLCipher
#
set -euo pipefail

PROFILE="${PROFILE:-release}"
FEATURES="${FEATURES-sqlcipher}"
IOS_MIN="${IOS_MIN:-26.0}"
MACOS_MIN="${MACOS_MIN:-26.0}"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
TARGET_DIR="${CARGO_TARGET_DIR:-${REPO_ROOT}/target}"
BUILD_DIR="${SCRIPT_DIR}/build"
OUTPUT="${BUILD_DIR}/TokuFFI.xcframework"

IOS_TARGET="aarch64-apple-ios"
SIM_TARGET="aarch64-apple-ios-sim"
MAC_TARGET="aarch64-apple-darwin"

cargo_args=(build -p toku-ffi)
if [[ "${PROFILE}" == "release" ]]; then
  cargo_args+=(--release)
fi
if [[ -n "${FEATURES}" ]]; then
  cargo_args+=(--features "${FEATURES}")
fi

echo "==> Ensuring Rust targets are installed"
rustup target add "${IOS_TARGET}" "${SIM_TARGET}" "${MAC_TARGET}" >/dev/null

echo "==> Building toku-ffi (${PROFILE}, features: ${FEATURES:-none})"
IPHONEOS_DEPLOYMENT_TARGET="${IOS_MIN}" cargo "${cargo_args[@]}" --target "${IOS_TARGET}"
IPHONEOS_DEPLOYMENT_TARGET="${IOS_MIN}" cargo "${cargo_args[@]}" --target "${SIM_TARGET}"
MACOSX_DEPLOYMENT_TARGET="${MACOS_MIN}" cargo "${cargo_args[@]}" --target "${MAC_TARGET}"

echo "==> Staging headers"
HEADERS="${BUILD_DIR}/include"
rm -rf "${HEADERS}"
mkdir -p "${HEADERS}"
cp "${REPO_ROOT}/crates/toku-ffi/toku.h" "${HEADERS}/toku.h"
cat > "${HEADERS}/module.modulemap" <<'EOF'
module CTokuFFI {
    header "toku.h"
    export *
}
EOF

echo "==> Creating ${OUTPUT}"
rm -rf "${OUTPUT}"
xcodebuild -create-xcframework \
  -library "${TARGET_DIR}/${IOS_TARGET}/${PROFILE}/libtoku_ffi.a" -headers "${HEADERS}" \
  -library "${TARGET_DIR}/${SIM_TARGET}/${PROFILE}/libtoku_ffi.a" -headers "${HEADERS}" \
  -library "${TARGET_DIR}/${MAC_TARGET}/${PROFILE}/libtoku_ffi.a" -headers "${HEADERS}" \
  -output "${OUTPUT}" >/dev/null

echo "Done: ${OUTPUT}"
