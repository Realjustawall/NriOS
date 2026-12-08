#!/usr/bin/env sh
set -eu
cd "$(dirname "$0")/../.."
avr_cc="${AVR_GCC:-avr-gcc}"
avr_copy="${AVR_OBJCOPY:-avr-objcopy}"
case "$#:$*" in
    0:) set -- atmega328p atmega2560 ;;
    1:atmega328p|1:atmega2560) ;;
    *) printf '%s\n' "Usage: $0 [atmega328p|atmega2560]" >&2; exit 2 ;;
esac
models="$*"
mkdir -p build/avr
python3 ports/common/generate-font.py --progmem ports/common/font8x8.rs build/avr/ssd1306_font.h
for model in $models; do
    case "$model" in
        atmega328p)
            boot0=0x7000 boot1=0x7800 boot2=0x7c00 boot3=0x7e00 arch=2 ;;
        atmega2560)
            boot0=0x3e000 boot1=0x3f000 boot2=0x3f800 boot3=0x3fc00 arch=3 ;;
    esac
    bootloader=$(printf '0x%x' "$((boot3 + 4))")
    out="build/avr/$model"
    mkdir -p "$out"
    for profile in nrios nrios-sim; do
        set --
        if [ "$profile" = nrios-sim ]; then set -- -DNRIOS_AVR_ECM_FIXTURE; fi
        "$avr_cc" -mmcu="$model" -DF_CPU=16000000UL "$@" -std=c17 -Os \
            -ffunction-sections -fdata-sections -Wall -Wextra -Werror \
            -Wl,--gc-sections,--section-start=.bootloader="$bootloader" \
            -Wl,--undefined=nrios_boot_reset_0,--section-start=.boot_reset0="$boot0" \
            -Wl,--undefined=nrios_boot_reset_1,--section-start=.boot_reset1="$boot1" \
            -Wl,--undefined=nrios_boot_reset_2,--section-start=.boot_reset2="$boot2" \
            -Wl,--undefined=nrios_boot_reset_3,--section-start=.boot_reset3="$boot3" \
            -Ibuild/avr ports/avr/firmware.c ports/avr/run.S ports/avr/boot-reset.S \
            -o "$out/$profile.elf"
        "$avr_copy" -O ihex -R .eeprom "$out/$profile.elf" "$out/$profile.hex"
    done
    for value in 101 202 301; do
        case "$value" in
            101) id=1; version=1; name=A ;;
            202) id=2; version=1; name=B ;;
            301) id=1; version=2; name=A ;;
        esac
        "$avr_cc" -mmcu="$model" -Os -mrelax -ffreestanding -fno-jump-tables \
            -ffunction-sections -fdata-sections -nostdlib -Wl,--gc-sections,-T,ports/avr/app.ld \
            -Isdk -DAPP_VALUE="$value" examples/counter.c -o "$out/app-$value.elf"
        python3 ports/avr/package.py "$out/app-$value.elf" "$out/app-$value.nra" \
            --id "$id" --version "$version" --name "$name" --arch "$arch"
    done
done
