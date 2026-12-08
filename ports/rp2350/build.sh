#!/usr/bin/env sh
set -eu
case "${1:-}" in
    --signed | --riscv-signed)
        if [ "$#" -ne 2 ]; then
            printf '%s\n' "Usage: $0 $1 /path/to/ed25519-public.pem" >&2
            exit 2
        fi
        key=$(realpath "$2")
        ;;
esac
cd "$(dirname "$0")/../.."
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/arm}"
manifest=ports/rp2350/Cargo.toml
board=thumbv8m.main-none-eabihf
sim=thumbv8m.main-none-eabi
riscv=riscv32imac-unknown-none-elf
output=build/rp2350
mkdir -p "$output"

build_board() {
    image="$1"
    shift
    cargo build --manifest-path "$manifest" --locked --release --target "$board" "$@"
    elf="$CARGO_TARGET_DIR/$board/release/nrios-rp2350"
    mkdir -p "$output"
    cp "$elf" "$output/$image.elf"
    llvm-objcopy -O binary "$elf" "$output/$image.bin"
    python3 ports/rp2350/uf2.py "$output/$image.bin" "$output/$image.uf2"
}

build_riscv() {
    mkdir -p "$output"
    cargo build --manifest-path "$manifest" --locked --release --target "$riscv" \
        --no-default-features --features "$2" --bin nrios-rp2350-riscv
    cp "$CARGO_TARGET_DIR/$riscv/release/nrios-rp2350-riscv" "$output/$1.elf"
}

pack_riscv() {
    llvm-objcopy -O binary "$output/$1.elf" "$output/$1.bin"
    python3 ports/rp2350/uf2.py --riscv "$output/$1.bin" "$output/$1.uf2"
}

case "${1:-}" in
    --riscv | --riscv-flash)
        if [ "$1" = "--riscv-flash" ]; then
            image=hazard3-flash
        else
            image=hazard3
            build_riscv nrios-rv-virt rv-virt
        fi
        build_riscv "nrios-$image" "$image"
        pack_riscv "nrios-$image"
        ;;
    --flash)
        build_board nrios-pico2-flash --no-default-features --features pico2-flash
        ;;
    --mpu)
        build_board nrios-pico2-mpu --no-default-features --features pico2-flash,protected-mpu
        cargo build --manifest-path "$manifest" --locked --release --target "$sim" \
            --no-default-features --features mps2,protected-mpu
        cp "$CARGO_TARGET_DIR/$sim/release/nrios-rp2350" build/rp2350/nrios-mpu-qemu.elf
        ;;
    --signed | --riscv-signed)
        NRIOS_ED25519_PUBKEY_HEX=$(python3 tools/signed-app.py public-key "$key")
        export NRIOS_ED25519_PUBKEY_HEX
        output="${NRIOS_SIGNED_OUTPUT_DIR:-build/rp2350/signed/$NRIOS_ED25519_PUBKEY_HEX}"
        if [ "$1" = "--riscv-signed" ]; then
            image=nrios-hazard3-signed
            build_riscv "$image" hazard3-flash,protected-pmp,signed-apps
            pack_riscv "$image"
        else
            image=nrios-pico2-signed
            build_board "$image" --no-default-features \
                --features pico2-flash,protected-mpu,signed-apps
        fi
        printf '%s\n' "$output/$image.uf2"
        ;;
    "")
        build_board nrios-pico2
        cargo build --manifest-path "$manifest" --locked --release --target "$sim" \
            --no-default-features --features mps2
        cp "$CARGO_TARGET_DIR/$sim/release/nrios-rp2350" build/rp2350/nrios-an505.elf
        ;;
    *)
        printf '%s\n' "Usage: $0 [--flash | --mpu | --signed PUBLIC_KEY | --riscv | --riscv-flash | --riscv-signed PUBLIC_KEY]" >&2
        exit 2
        ;;
esac
