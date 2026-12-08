#!/usr/bin/env sh
set -eu
if [ "$#" -ne 1 ]; then
    printf '%s\n' 'Usage: ports/rp2040/build-signed.sh /path/to/ed25519-public.pem' >&2
    exit 2
fi
key=$(realpath "$1")
cd "$(dirname "$0")/../.."
NRIOS_ED25519_PUBKEY_HEX=$(python3 tools/signed-app.py public-key "$key")
export NRIOS_ED25519_PUBKEY_HEX
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/arm-signed}/$NRIOS_ED25519_PUBKEY_HEX"
output="${NRIOS_SIGNED_OUTPUT_DIR:-build/rp2040/signed/$NRIOS_ED25519_PUBKEY_HEX}"
cargo build --locked --release --target thumbv6m-none-eabi -p nrios-rp2040 --features protected-mpu,signed-apps
mkdir -p "$output"
cp "$CARGO_TARGET_DIR/thumbv6m-none-eabi/release/nrios-rp2040" "$output/nrios-signed-board.elf"
llvm-objcopy -O binary "$output/nrios-signed-board.elf" "$output/nrios-signed-board.bin"
python3 ports/rp2040/uf2.py "$output/nrios-signed-board.bin" "$output/nrios-pico-signed.uf2"
printf '%s\n' "$output/nrios-pico-signed.uf2"
