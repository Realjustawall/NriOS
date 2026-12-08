#!/usr/bin/env python3
"""Package a Pico 2 development image for USB BOOTSEL."""

import argparse
from pathlib import Path
import struct

START = 0x10000000
PAGE = 256
FIRMWARE_LIMIT = 0x3F0000
FAMILY = 0xE48BFF59
RISCV_FAMILY = 0xE48BFF5A
ABSOLUTE_FAMILY = 0xE48BFF57
# Single-item IMAGE_DEF emitted by rp235x-hal's ImageDef::secure_exe():
# marker, RP2350 ARM Secure executable item, end item, loop offset, end marker.
IMAGE_DEF = (0xFFFFDED3, 0x10210142, 0x000001FF, 0, 0xAB123579)


def block(flags, address, number, count, family, payload):
    return (
        struct.pack("<8I", 0x0A324655, 0x9E5D5157, flags, address, PAGE, number, count, family)
        + payload.ljust(476, b"\0")
        + struct.pack("<I", 0x0AB16F30)
    )


def encode(data, *, riscv=False):
    if not 28 <= len(data) <= FIRMWARE_LIMIT:
        raise ValueError("firmware must fit below the Pico 2 journal region")
    if riscv:
        if len(data) < 32:
            raise ValueError("truncated RP2350 RISC-V executable block")
        start, image_type, entry_item, reset, stack, end, link, end_marker = struct.unpack_from("<8I", data)
        if (start, image_type, entry_item, end, link, end_marker) != (
            0xFFFFDED3, 0x11010142, 0x00000344, 0x000004FF, 0, 0xAB123579
        ):
            raise ValueError("invalid RP2350 RISC-V executable block")
        if reset % 2 or not START + 32 <= reset < START + len(data):
            raise ValueError("invalid RP2350 RISC-V entry point")
        if stack % 16:
            raise ValueError("unaligned RP2350 RISC-V stack pointer")
    else:
        stack, reset = struct.unpack_from("<II", data)
    if not 0x20000000 < stack <= 0x20082000 or stack % 8:
        raise ValueError("invalid Pico 2 initial stack pointer")
    if not riscv and (reset & 1 == 0 or not START + 8 <= (reset & ~1) < START + len(data)):
        raise ValueError("invalid Thumb reset vector")
    if not riscv and not any(
        struct.unpack_from("<5I", data, offset) == IMAGE_DEF
        for offset in range(8, min(4096, len(data)) - 19, 4)
    ):
        raise ValueError("RP2350 boot metadata is missing from the first 4 KiB")

    # Same ignored absolute block as picotool's RP2350-E10 workaround.
    yield block(0xA000, 0x10FFFF00, 0, 2, ABSOLUTE_FAMILY,
                b"\xef" * PAGE + struct.pack("<I", 0x9957E304))
    pages = (len(data) + PAGE - 1) // PAGE
    for index in range(pages):
        offset = index * PAGE
        yield block(0x2000, START + offset, index, pages, RISCV_FAMILY if riscv else FAMILY,
                    data[offset:offset + PAGE].ljust(PAGE, b"\xff"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("uf2", type=Path)
    parser.add_argument("--riscv", action="store_true")
    args = parser.parse_args()
    args.uf2.write_bytes(b"".join(encode(args.binary.read_bytes(), riscv=args.riscv)))
