#!/bin/sh
# Xcode Cloud runs this after cloning. The macOS app is Rust (GPUI), built by
# scripts/xcode-build-rust.sh during the Xcode build, so install a Rust toolchain
# for both Mac architectures. The iOS app needs nothing extra.
set -eu
if [ "${CI_XCODE_SCHEME:-}" = "OpenDeckOS-macOS" ]; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  "$HOME/.cargo/bin/rustup" target add aarch64-apple-darwin x86_64-apple-darwin
fi
