#!/usr/bin/env sh
set -eu
if [ "$#" -eq 2 ]; then
    key=$(realpath "$2")
fi
cd "$(dirname "$0")/../.."
if [ "$#" -ne 0 ]; then
    if [ "$#" -ne 2 ] || [ "$1" != "--signed" ]; then
        printf '%s\n' 'Usage: ports/stm32f405/build.sh [--signed /path/to/ed25519-public.pem]' >&2
        exit 2
    fi
    NRIOS_ED25519_PUBKEY_HEX=$(python3 tools/signed-app.py public-key "$key")
    export NRIOS_ED25519_PUBKEY_HEX
    export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/arm-signed}/$NRIOS_ED25519_PUBKEY_HEX"
    output="${NRIOS_SIGNED_OUTPUT_DIR:-build/stm32f405/signed/$NRIOS_ED25519_PUBKEY_HEX}"
    cargo build --locked --release --target thumbv7em-none-eabi -p nrios-stm32f405 --features signed-apps
    mkdir -p "$output"
    cp "$CARGO_TARGET_DIR/thumbv7em-none-eabi/release/nrios-stm32f405" "$output/nrios-signed-board.elf"
    llvm-objcopy -O binary "$output/nrios-signed-board.elf" "$output/nrios-signed-board.bin"
    printf '%s\n' "$output/nrios-signed-board.bin"
    exit
fi
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/arm}"
output=build/stm32f405
mkdir -p "$output"
elf="$CARGO_TARGET_DIR/thumbv7em-none-eabi/release/nrios-stm32f405"
cargo build --locked --release --target thumbv7em-none-eabi -p nrios-stm32f405
cp "$elf" "$output/nrios-board.elf"
llvm-objcopy -O binary "$elf" "$output/nrios-board.bin"
cargo build --locked --release --target thumbv7em-none-eabi -p nrios-stm32f405 --features protected-mpu
cp "$elf" "$output/nrios-mpu-board.elf"
cargo build --locked --release --target thumbv7em-none-eabi -p nrios-stm32f405 --features qemu-volatile
cp "$elf" "$output/nrios-qemu.elf"
cargo build --locked --release --target thumbv7em-none-eabi -p nrios-stm32f405 --features qemu-volatile,protected-mpu
cp "$elf" "$output/nrios-mpu-qemu.elf"
cargo build --locked --release --target thumbv7em-none-eabi -p nrios-stm32f405 --features qemu-modules,protected-mpu
cp "$elf" "$output/nrios-modules-qemu.elf"
