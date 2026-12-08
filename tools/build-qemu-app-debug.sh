#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/.."
case "${1:-}" in
  esp32c3) target=riscv32imc-unknown-none-elf; mode=dio ;;
  esp32c6) target=riscv32imac-unknown-none-elf; mode=dout ;;
  *) echo "Usage: $0 esp32c3|esp32c6" >&2; exit 2 ;;
esac
out="$(pwd)/build/qemu-app-debug/$1"
mkdir -p "$out"
CARGO_PROFILE_RELEASE_DEBUG=2 cargo build --locked --release --target "$target" \
    --bin nrios-esp32c3 -p nrios-esp32c3 --no-default-features --features "$1,qemu-app-debug"
cp "${CARGO_TARGET_DIR:-target}/$target/release/nrios-esp32c3" "$out/nrios.elf"
"${ESPFLASH:-espflash}" save-image --skip-update-check --chip "$1" --flash-mode "$mode" \
    --flash-size 4mb --partition-table-offset 0x8000 \
    --partition-table firmware/partitions.csv --merge "$out/nrios.elf" "$out/nrios.bin"
