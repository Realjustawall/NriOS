#!/usr/bin/env python3
"""Construct a disposable ESP8266 emulator snapshot, never a hardware installer."""
import argparse
from pathlib import Path
import struct

MARKER, START, END, SIZE = 0x7F000, 0x80000, 0x84000, 0x100000


def build(rom_image):
    if not (8 <= len(rom_image) <= MARKER and rom_image[:4] == b"\xe9\x02\x02\x20"):
        raise ValueError("expected a two-segment ESP8266 V1 DIO / 1 MiB image")
    entry = struct.unpack_from("<I", rom_image, 4)[0]
    offset, checksum, segments = 8, 0xEF, {}
    for _ in range(2):
        address, size = struct.unpack_from("<II", rom_image, offset)
        offset += 8
        if address not in (0x40100000, 0x3FFE8000) or address in segments:
            raise ValueError("unexpected ESP8266 segment")
        if not (0 < size <= 16384 and size % 4 == 0 and offset + size <= len(rom_image)):
            raise ValueError("invalid ESP8266 segment bounds")
        segments[address] = size
        for byte in rom_image[offset:offset + size]:
            checksum ^= byte
        offset += size
    end = offset | 15
    if not (0x40100000 <= entry < 0x40100000 + segments[0x40100000] and
            end == len(rom_image) - 1 and checksum == rom_image[end]):
        raise ValueError("invalid ESP8266 entry or image checksum")
    flash = bytearray(b"\xff" * SIZE)
    flash[:len(rom_image)] = rom_image
    struct.pack_into("<8I", flash, MARKER, 0x46584C4E, 0x314A3630,
                     SIZE, MARKER, START, END, 4096, 2)
    return bytes(flash)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("rom", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.write_bytes(build(args.rom.read_bytes()))
