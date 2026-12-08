#!/usr/bin/env sh
# Offline ESP32-S2 probe build. Never opens a device or flashes hardware.
set -eu
cd "$(dirname "$0")/.."
out="${NRIOS_S2_OUTPUT_DIR:-build/esp32s2-probe}"
mkdir -p "$out"
"${NRIOS_XTENSA_S2_GCC:-xtensa-esp32s2-elf-gcc}" \
    -mabi=call0 -mno-longcalls -fno-use-linker-plugin -nostdlib -ffreestanding -fno-builtin \
    -Iports/common -ffunction-sections -fdata-sections -falign-functions=4 -Os -Wall -Wextra -Werror \
    -Wl,--gc-sections,-T,ports/esp32s2/probe.ld \
    ports/esp32s2/start.S ports/esp32s2/hardware.c ports/common/serial_probe.c \
    ports/esp32xtensa/app_desc.c -o "$out/probe.elf"
"${ESPFLASH:-espflash}" save-image --skip-update-check --chip esp32s2 \
    --flash-size 4mb --flash-mode dio --flash-freq 40mhz --partition-table-offset 0x8000 \
    --partition-table ports/esp32s2/probe-partitions.csv --merge "$out/probe.elf" "$out/probe.bin"
