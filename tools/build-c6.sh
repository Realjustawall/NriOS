#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release --target riscv32imac-unknown-none-elf \
    -p nrios-esp32c3 --no-default-features --features esp32c6
mkdir -p build
"${ESPFLASH:-espflash}" save-image --skip-update-check --chip esp32c6 \
    --flash-size 4mb --flash-mode dout --partition-table-offset 0x8000 \
    --partition-table firmware/partitions.csv --merge \
    "${CARGO_TARGET_DIR:-target}/riscv32imac-unknown-none-elf/release/nrios-esp32c3" \
    build/nrios-esp32c6.bin
