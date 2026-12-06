#!/bin/sh
# Xcode build phase of the macOS app target (ios/project.yml): build the GPUI app with
# cargo for every architecture Xcode asks for, and put the binary into the app bundle.
# Xcode signs the bundle afterwards. Used locally and by Xcode Cloud.
set -eu
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"
ROOT="$SRCROOT/.."
# Own target dir: a different rustc (e.g. Homebrew's) may have built target/ already.
export CARGO_TARGET_DIR="$ROOT/target/xcode"
FLAG=--release; DIR=release
if [ "${CONFIGURATION:-Release}" = "Debug" ]; then FLAG=; DIR=debug; fi
SDK=$(xcrun --sdk macosx --show-sdk-path)
BINS=
for arch in ${ARCHS:-arm64}; do
  case "$arch" in
    arm64) T=aarch64-apple-darwin ;;
    x86_64) T=x86_64-apple-darwin ;;
    *) echo "unsupported arch $arch" >&2; exit 1 ;;
  esac
  command -v rustup >/dev/null && rustup target add "$T" >/dev/null 2>&1 || true
  # Clean environment: Xcode exports hundreds of build settings, and some break rustc
  # (MACOSX_DEPLOYMENT_TARGET makes proc-macro crates fail to load). Rust's own
  # minimum macOS (11 on arm64, 10.12 on x86_64) is below the app's 12.0 anyway.
  env -i HOME="$HOME" PATH="$PATH" SDKROOT="$SDK" ${RUSTUP_TOOLCHAIN:+RUSTUP_TOOLCHAIN="$RUSTUP_TOOLCHAIN"} CARGO_TARGET_DIR="$CARGO_TARGET_DIR" \
    cargo build --manifest-path "$ROOT/Cargo.toml" -p opendeckos $FLAG --target "$T"
  BINS="$BINS $CARGO_TARGET_DIR/$T/$DIR/opendeckos"
done
mkdir -p "$TARGET_BUILD_DIR/$EXECUTABLE_FOLDER_PATH"
# shellcheck disable=SC2086
lipo -create $BINS -output "$TARGET_BUILD_DIR/$EXECUTABLE_PATH"
