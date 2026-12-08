#!/usr/bin/env sh
# Offline LX106 build. Packaging does not open a serial port.
set -eu
cd "$(dirname "$0")/.."
case "${1-}" in
    "") fixture=0; default=build/esp8266-probe ;;
    --lifecycle-selftest) fixture=1; default=build/esp8266-lifecycle ;;
    *) echo "usage: $0 [--lifecycle-selftest]" >&2; exit 2 ;;
esac
out="${NRIOS_ESP8266_OUTPUT_DIR:-$default}"
set --
if [ "$fixture" = 1 ]; then
    set -- -mlongcalls -DNRIOS_LX106_TRIAL -Iports/esp32xtensa \
        ports/esp8266/lifecycle.c ports/esp8266/native.S
fi
mkdir -p "$out"
"${NRIOS_LX106_GCC:-xtensa-lx106-elf-gcc}" \
    -mtext-section-literals -Iports/common -nostdlib -ffreestanding -fno-builtin \
    -Os -Wall -Wextra -Werror -ffunction-sections -fdata-sections \
    -Wl,--gc-sections,-T,ports/esp8266/probe.ld \
    ports/esp8266/start.S ports/esp8266/hardware.c ports/common/serial_probe.c "$@" -o "$out/probe.elf"
"${PYTHON:-python3}" -m esptool --chip esp8266 elf2image --version 1 \
    --flash_mode dio --flash_freq 40m --flash_size 1MB -o "$out/probe-" "$out/probe.elf"
if [ "$fixture" = 1 ]; then
    "${PYTHON:-python3}" tools/esp8266-lifecycle-image.py "$out/probe-0x00000.bin" "$out/lifecycle.bin"
fi
