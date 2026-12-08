#!/usr/bin/env python3
"""Package a freestanding, slot-position-independent ATmega328P application ELF."""

import argparse
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib


def package(elf, app_id, version, name, stack, objdump, objcopy, nm, arch):
    name = name.encode("ascii")
    if not 1 <= app_id <= 0xFFFFFFFF or not 1 <= version <= 0xFFFFFFFF:
        raise ValueError("ID and version must be nonzero u32 values")
    if not 1 <= len(name) <= 16 or any(not 32 <= value <= 126 for value in name):
        raise ValueError("name must contain 1–16 printable ASCII bytes")
    if not 16 <= stack <= 256 or stack % 16:
        raise ValueError("stack declaration must be 16–256 bytes and aligned to 16")
    symbols = subprocess.check_output([nm, str(elf)], text=True).splitlines()
    entry = next((int(line.split()[0], 16) for line in symbols if line.split()[-1] == "nrios_app_main"), None)
    if entry is None:
        raise ValueError("missing nrios_app_main entry")
    sections = subprocess.check_output([objdump, "-h", str(elf)], text=True).splitlines()
    for line, flags in zip(sections, sections[1:]):
        fields = line.split()
        if len(fields) >= 5 and fields[0].isdigit() and "ALLOC" in flags:
            if fields[1] != ".text" and int(fields[2], 16):
                raise ValueError(f"unsupported allocated section {fields[1]}")
            if fields[1] == ".text" and fields[3] != "00000000":
                raise ValueError("link the Nano text section at zero")
    instructions = subprocess.check_output([objdump, "-d", str(elf)], text=True).splitlines()
    for line in instructions:
        parts = line.split("\t")
        if len(parts) > 2 and parts[2].strip().split()[:1] in (["jmp"], ["call"]):
            raise ValueError("absolute calls/jumps prevent relocation between flash banks")
    with tempfile.TemporaryDirectory(prefix="nrios-avr-package-") as directory:
        binary = Path(directory) / "app.bin"
        subprocess.run([objcopy, "-O", "binary", "-j", ".text", str(elf), str(binary)], check=True)
        code = binary.read_bytes()
    if not 4 <= len(code) <= 384 or len(code) % 4 or entry % 2 or entry + 2 > len(code):
        raise ValueError("invalid code length or entry address")
    header = struct.pack("<4sHHIIHHHH16sI", b"NRA1", arch, 1, app_id, version, len(code), entry, stack, 0, name, zlib.crc32(code))
    return header + struct.pack("<I", zlib.crc32(header)) + code


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("elf", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--id", type=int, required=True)
    parser.add_argument("--version", type=int, required=True)
    parser.add_argument("--name", required=True)
    parser.add_argument("--stack", type=int, default=128)
    parser.add_argument("--arch", type=int, choices=[2, 3], default=2)
    parser.add_argument("--objdump", default="avr-objdump")
    parser.add_argument("--objcopy", default="avr-objcopy")
    parser.add_argument("--nm", default="avr-nm")
    args = parser.parse_args()
    args.output.write_bytes(package(args.elf, args.id, args.version, args.name, args.stack, args.objdump, args.objcopy, args.nm, args.arch))
