#!/usr/bin/env sh
# QEMU bring-up only. Not a supported installer image.
set -eu
cd "$(dirname "$0")/.."
case "${1-}" in
    "") features=esp32p4; output=nrios-esp32p4-probe.bin ;;
    --clic-selftest) features=p4-clic-selftest; output=nrios-esp32p4-clic.bin ;;
    --storage-selftest) features=p4-storage-selftest; output=nrios-esp32p4-storage.bin ;;
    --lifecycle-selftest) features=p4-lifecycle-selftest; output=nrios-esp32p4-lifecycle.bin ;;
    *) echo "usage: $0 [--clic-selftest|--storage-selftest|--lifecycle-selftest]" >&2; exit 2 ;;
esac
cargo build --locked --release --target riscv32imafc-unknown-none-elf \
    -p nrios-esp32c3 --bin nrios-esp32p4 --no-default-features --features "$features"
mkdir -p build
set --
mode=dio
if [ "$features" = p4-storage-selftest ] || [ "$features" = p4-lifecycle-selftest ]; then
    # The P4 QEMU raw flash read is byte-shifted with this fixture in DIO.
    mode=dout
    set -- --partition-table firmware/partitions-p4-storage-fixture.csv
fi
"${ESPFLASH:-espflash}" save-image --skip-update-check --chip esp32p4 \
    --flash-size 4mb --flash-mode "$mode" --flash-freq 40mhz --partition-table-offset 0x8000 \
    "$@" --merge "${CARGO_TARGET_DIR:-target}/riscv32imafc-unknown-none-elf/release/nrios-esp32p4" \
    "build/$output"
