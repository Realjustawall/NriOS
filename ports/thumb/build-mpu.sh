#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/arm}"
mkdir -p build/stm32f100 build/rp2040

# QEMU's Cortex-M3 has an MPU. The physical STM32F100RB does not.
cargo build --locked --release --target thumbv7m-none-eabi -p nrios-stm32f100 --features qemu-volatile,protected-mpu
cp "$CARGO_TARGET_DIR/thumbv7m-none-eabi/release/nrios-stm32f100" build/stm32f100/nrios-mpu-qemu.elf

cargo build --locked --release --target thumbv6m-none-eabi -p nrios-rp2040 --features protected-mpu
cp "$CARGO_TARGET_DIR/thumbv6m-none-eabi/release/nrios-rp2040" build/rp2040/nrios-mpu-board.elf
llvm-objcopy -O binary build/rp2040/nrios-mpu-board.elf build/rp2040/nrios-mpu-board.bin
python3 ports/rp2040/uf2.py build/rp2040/nrios-mpu-board.bin build/rp2040/nrios-pico-mpu.uf2

# The volatile build verifies that the emulator without an MPU fails closed.
cargo build --locked --release --target thumbv6m-none-eabi -p nrios-rp2040 --features qemu-volatile,protected-mpu
llvm-objcopy -O binary "$CARGO_TARGET_DIR/thumbv6m-none-eabi/release/nrios-rp2040" build/rp2040/nrios-mpu-sim.bin
