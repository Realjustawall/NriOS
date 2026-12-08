#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/.."
CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=8 \
    cargo build --locked --release -p nrios-studio
exec "${CARGO_TARGET_DIR:-target}/release/nrios-studio" "$PWD"
