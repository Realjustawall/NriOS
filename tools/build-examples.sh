#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/.."
case "${NRIOS_EXAMPLE_TARGET:-esp32c3}" in
    esp32c3) out=build/apps; architecture=1 ;;
    esp32c6) out=build/apps-c6; architecture=5 ;;
    *) printf '%s\n' 'Choose esp32c3 or esp32c6 for these RV32 examples' >&2; exit 2 ;;
esac
mkdir -p "$out"
cc="${CLANG:-clang}"
build_c() {
    "$cc" --target=riscv32-unknown-none-elf -march=rv32imc -mabi=ilp32 \
        -Os -ffreestanding -ffunction-sections -fdata-sections -fPIC \
        -mno-relax -fno-unwind-tables -fno-asynchronous-unwind-tables \
        -nostdlib -fuse-ld=lld -Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld \
        -Isdk -DAPP_VALUE="$2" examples/counter.c -o "$out/$1.elf"
}
build_c counter 101
build_c counter-v2 301
rustc --edition 2024 --target riscv32imc-unknown-none-elf -C opt-level=s \
    -C panic=abort -C relocation-model=pic -C link-arg=--no-relax \
    -C link-arg=-Tsdk/rv32-app.ld examples/signal.rs -o "$out/signal.elf"
python3 tools/nrios.py pack "$out/counter.elf" "$out/counter.nra" --architecture "$architecture" --id 1 --version 1 --name Counter
python3 tools/nrios.py pack "$out/counter-v2.elf" "$out/counter-v2.nra" --architecture "$architecture" --id 1 --version 2 --name Counter
python3 tools/nrios.py pack "$out/signal.elf" "$out/signal.nra" --architecture "$architecture" --id 2 --version 1 --name Signal
