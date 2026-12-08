#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/../.."
out=build/stm32f205
mkdir -p "$out"
target=thumbv7m-none-eabi
elf="${CARGO_TARGET_DIR:-target}/$target/release/nrios-stm32f205"
cargo build --locked --release --target "$target" -p nrios-stm32f205
cp "$elf" "$out/nrios-probe-qemu.elf"
cargo build --locked --release --target "$target" -p nrios-stm32f205 --features qemu-volatile
cp "$elf" "$out/nrios-qemu.elf"
