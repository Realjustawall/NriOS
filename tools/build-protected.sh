#!/usr/bin/env sh
set -eu
if [ "$#" -lt 1 ] || [ "$#" -gt 2 ]; then
    printf '%s\n' 'Usage: tools/build-protected.sh /path/to/ed25519-public.pem [esp32c3|esp32c6]' >&2
    exit 2
fi
key=$(realpath "$1")
chip=${2:-esp32c3}
case "$chip" in
    esp32c3)
        target=riscv32imc-unknown-none-elf
        set --
        ;;
    esp32c6)
        target=riscv32imac-unknown-none-elf
        set -- --flash-mode dout
        ;;
    *)
        printf '%s\n' 'Expected esp32c3 or esp32c6.' >&2
        exit 2
        ;;
esac
cd "$(dirname "$0")/.."
NRIOS_ED25519_PUBKEY_HEX=$(python3 tools/signed-app.py public-key "$key")
export NRIOS_ED25519_PUBKEY_HEX
cargo build --locked --release --target "$target" -p nrios-esp32c3 \
    --no-default-features --features "$chip,signed-apps"
mkdir -p build
"${ESPFLASH:-espflash}" save-image --skip-update-check --chip "$chip" "$@" \
    --flash-size 4mb --partition-table-offset 0x8000 \
    --partition-table firmware/partitions.csv --merge \
    "${CARGO_TARGET_DIR:-target}/$target/release/nrios-esp32c3" \
    "${NRIOS_PROTECTED_IMAGE:-build/nrios-$chip-protected.bin}"
