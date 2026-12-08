#!/usr/bin/env sh
set -eu
model="${1:-esp32}"
key=
case "$#" in
    0|1) ;;
    3)
        if [ "$2" != "--signed" ]; then
            printf '%s\n' 'Expected --signed followed by an Ed25519 public PEM.' >&2
            exit 2
        fi
        key=$(realpath "$3")
        ;;
    *)
        printf '%s\n' 'Usage: ports/esp32xtensa/build.sh [esp32|esp32s3] [--signed /path/to/ed25519-public.pem]' >&2
        exit 2
        ;;
esac
cd "$(dirname "$0")/../.."
set --
case "$model" in
    esp32)
        define=-DNRIOS_ESP32
        output=build/esp32xtensa
        compiler="${NRIOS_XTENSA_GCC:-xtensa-esp32-elf-gcc}"
        if [ "${NRIOS_LX6_JOURNAL:-0}" = 1 ]; then
            set -- -DNRIOS_LX6_JOURNAL ports/esp32xtensa/spi_flash.c ports/esp32xtensa/journal.c
        fi
        ;;
    esp32s3)
        define=-DNRIOS_ESP32S3
        set -- ports/esp32xtensa/spi_flash.c ports/esp32xtensa/journal.c
        output=build/esp32s3xtensa
        compiler="${NRIOS_XTENSA_S3_GCC:-xtensa-esp32s3-elf-gcc}"
        ;;
    *)
        printf '%s\n' 'Expected esp32 or esp32s3.' >&2
        exit 2
        ;;
esac
flash_output="${NRIOS_XTENSA_FLASH_OUTPUT_DIR:-}"
if [ "${NRIOS_S3_FLASH_ELF:-0}" = 1 ]; then
    [ "$model" = esp32s3 ] || { printf '%s\n' 'Flash ELF requires esp32s3.' >&2; exit 2; }
    flash_output="${NRIOS_S3_FLASH_OUTPUT_DIR:-build/esp32s3xtensa/flash}"
fi
if [ -n "$flash_output" ]; then
    output="$flash_output"
    set -- "$@" ports/esp32xtensa/app_desc.c
fi
if [ -n "$key" ]; then
    public_key=$(python3 tools/signed-app.py public-key "$key")
    if [ -z "$flash_output" ]; then
        output="${NRIOS_SIGNED_OUTPUT_DIR:-$output/signed/$public_key}"
    fi
    vendor=ports/esp32xtensa/vendor/monocypher
    set -- "$@" -DNRIOS_SIGNED_APPS "-DNRIOS_ED25519_PUBKEY_HEX=\"$public_key\"" \
        ports/esp32xtensa/policy.c "$vendor/monocypher.c" "$vendor/monocypher-ed25519.c"
fi
mkdir -p "$output"
python3 ports/common/generate-font.py ports/common/font8x8.rs "$output/ssd1306_font.h"
"$compiler" "$define" \
    -mabi=call0 -mno-longcalls -fno-use-linker-plugin -nostdlib -ffreestanding -fno-builtin \
    -ffunction-sections -fdata-sections -falign-functions=4 -Os -Wall -Wextra -Werror \
    -Isdk -I"$output" -Wl,--gc-sections,-T,"ports/esp32xtensa/memory-$model.ld",-T,ports/esp32xtensa/kernel.ld \
    ports/esp32xtensa/start.S ports/esp32xtensa/native.S ports/esp32xtensa/firmware.c \
    ports/esp32xtensa/gpio.c ports/esp32xtensa/i2c.c ports/esp32xtensa/i2c_modules.c ports/esp32xtensa/spi.c \
    ports/esp32xtensa/adc.c ports/esp32xtensa/compiler_rt.c ports/esp32xtensa/ecm.c \
    ports/esp32xtensa/pwm.c ports/esp32xtensa/tasks.c "$@" \
    -o "$output/nrios-qemu.elf"
[ -z "$key" ] || printf '%s\n' "$output/nrios-qemu.elf"
