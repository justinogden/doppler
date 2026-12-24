#!/bin/bash
# Builds target/bundle/Doppler.app and its zip on a Mac. It is signed for this machine only, unless
# APPLE_SIGN_IDENTITY names a Developer ID certificate to sign it for everyone.
set -euo pipefail
cd "$(dirname "$0")/.."

# Rune's bundler, at the revision the app is built with. Does nothing when it's already installed.
rev=$(sed -n 's/^rune = .*rev = "\([0-9a-f]*\)".*/\1/p' Cargo.toml)
cargo install --locked --git https://github.com/anomalyco/rune --rev "$rev" rune-cli

rune bundle --entitlements assets/doppler.entitlements
