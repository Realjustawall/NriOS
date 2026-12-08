#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release --target riscv32imc-unknown-none-elf -p nrios-esp32c3
mkdir -p build
"${ESPFLASH:-espflash}" save-image --skip-update-check --chip esp32c3 \
    --flash-size 4mb --partition-table-offset 0x8000 \
    --partition-table firmware/partitions.csv --merge \
    "${CARGO_TARGET_DIR:-target}/riscv32imc-unknown-none-elf/release/nrios-esp32c3" build/nrios-esp32c3.bin
