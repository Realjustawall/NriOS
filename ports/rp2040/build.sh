#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/arm}"
mkdir -p build/rp2040
cargo build --locked --release --target thumbv6m-none-eabi -p nrios-rp2040
elf="$CARGO_TARGET_DIR/thumbv6m-none-eabi/release/nrios-rp2040"
cp "$elf" build/rp2040/nrios-board.elf
llvm-objcopy -O binary "$elf" build/rp2040/nrios-board.bin
python3 ports/rp2040/uf2.py build/rp2040/nrios-board.bin build/rp2040/nrios-pico.uf2
cargo build --locked --release --target thumbv6m-none-eabi -p nrios-rp2040 --features qemu-volatile
cp "$elf" build/rp2040/nrios-sim.elf
llvm-objcopy -O binary "$elf" build/rp2040/nrios-sim.bin
