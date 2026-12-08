#!/usr/bin/env python3
"""Package the physical Pico image for RP2040 USB BOOTSEL."""

import argparse
from pathlib import Path
import struct

START = 0x10000000
PROFILE_END = 0x1F0000
FAMILY = 0xE48BFF56
PAGE = 256


def encode(data):
    if not 272 <= len(data) <= PROFILE_END:
        raise ValueError("firmware must include boot2 and stay below the app flash region")
    stack, reset = struct.unpack_from("<II", data, PAGE)
    if not 0x20000000 < stack <= 0x20042000 or stack % 8:
        raise ValueError("invalid Pico initial stack pointer")
    if reset & 1 == 0 or not START + PAGE <= (reset & ~1) < START + len(data):
        raise ValueError("invalid Thumb reset vector")
    blocks = (len(data) + PAGE - 1) // PAGE
    for index in range(blocks):
        address = START + index * PAGE
        page = data[index * PAGE:(index + 1) * PAGE].ljust(PAGE, b"\xff")
        yield struct.pack("<8I", 0x0A324655, 0x9E5D5157, 0x2000, address, PAGE, index, blocks, FAMILY) + page.ljust(476, b"\0") + struct.pack("<I", 0x0AB16F30)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("uf2", type=Path)
    args = parser.parse_args()
    args.uf2.write_bytes(b"".join(encode(args.binary.read_bytes())))
