#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/arm}"
mkdir -p build/stm32f100
cargo build --locked --release --target thumbv7m-none-eabi -p nrios-stm32f100
cp "$CARGO_TARGET_DIR/thumbv7m-none-eabi/release/nrios-stm32f100" build/stm32f100/nrios-board.elf
cargo build --locked --release --target thumbv7m-none-eabi -p nrios-stm32f100 --features qemu-volatile
cp "$CARGO_TARGET_DIR/thumbv7m-none-eabi/release/nrios-stm32f100" build/stm32f100/nrios-qemu.elf
cargo build --locked --release --target thumbv7m-none-eabi -p nrios-stm32f100 --features qemu-modules
cp "$CARGO_TARGET_DIR/thumbv7m-none-eabi/release/nrios-stm32f100" build/stm32f100/nrios-modules-qemu.elf
