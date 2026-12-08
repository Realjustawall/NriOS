#!/usr/bin/env python3
"""Verify the S2 ELF and flash image, and host-test its exact probe decoder."""
import argparse
import ctypes
import hashlib
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import nrios

IRAM = (0x40028000, 0x40030000)
DRAM = (0x3FFC8000, 0x3FFD0000)
DROM, IROM = 0x3F000020, 0x40080020


def parse_image(data, base, limit):
    assert data[base] == 0xE9
    assert struct.unpack_from("<H", data, base + 12)[0] == 2, "wrong esptool chip ID"
    count = data[base + 1]
    assert 1 <= count <= 16
    entry = struct.unpack_from("<I", data, base + 4)[0]
    offset, checksum, segments = base + 24, 0xEF, []
    for _ in range(count):
        assert offset + 8 <= limit
        address, size = struct.unpack_from("<II", data, offset)
        offset += 8
        assert 0 < size <= limit - offset
        payload = data[offset:offset + size]
        for byte in payload:
            checksum ^= byte
        segments.append((address, offset, payload))
        offset += size
    end = base + ((offset - base) | 15)
    assert end + 33 <= limit and data[end] == checksum, "ESP image checksum"
    assert data[base + 23] == 1
    assert hashlib.sha256(data[base:end + 1]).digest() == data[end + 1:end + 33]
    return entry, segments


def inspect_artifacts(elf, flash):
    assert elf[:7] == b"\x7fELF\x01\x01\x01"
    header = struct.unpack_from("<HHIIIIIHHHHHH", elf, 16)
    kind, machine, _, entry, phoff, shoff, _, ehsize, phsize, phnum, shsize, shnum, _ = header
    assert (kind, machine, ehsize, phsize, shsize) == (2, 94, 52, 32, 40)
    expected_segments = {
        IRAM[0]: (IRAM[1], 5), DRAM[0]: (DRAM[1], 6),
        DROM: (DROM + 256, 4), IROM: (IROM + 4096, 5),
    }
    loaded = {}
    for index in range(phnum):
        typ, offset, vaddr, paddr, filesize, memsize, flags, _ = struct.unpack_from(
            "<IIIIIIII", elf, phoff + index * phsize)
        assert typ == 1 and paddr == vaddr and vaddr not in loaded
        end, want_flags = expected_segments[vaddr]
        assert 0 < memsize <= end - vaddr and flags == want_flags
        assert filesize <= memsize and offset + filesize <= len(elf)
        loaded[vaddr] = elf[offset:offset + filesize]
    assert loaded.keys() == expected_segments.keys()
    assert IRAM[0] + 0x400 <= entry < IRAM[0] + len(loaded[IRAM[0]])
    for index in range(shnum):
        _, shtype, flags = struct.unpack_from("<III", elf, shoff + index * shsize)
        assert shtype not in (4, 9), "linked probe still contains relocations"
        assert flags & 0x5 != 0x5, "writable executable section"

    assert len(flash) == 4 * 1024 * 1024
    parse_image(flash, 0x1000, 0x8000)
    table = flash[0x8000:0x8060]
    assert struct.unpack_from("<HBBII16sI", table) == (
        0x50AA, 0, 0, 0x10000, 0x100000, b"factory" + bytes(9), 0)
    assert table[32:48] == b"\xeb\xeb" + b"\xff" * 14
    assert table[48:64] == hashlib.md5(table[:32]).digest()
    assert table[64:] == b"\xff" * 32
    image_entry, segments = parse_image(flash, 0x10000, 0x110000)
    assert image_entry == entry and segments[0][0] == DROM
    assert struct.unpack_from("<I", segments[0][2])[0] == 0xABCD5432
    consumed = set()
    for address, offset, image_data in segments:
        if address == 0:
            assert not any(image_data)  # MMU page-alignment padding.
            continue
        elf_data = loaded[address]
        assert address not in consumed and elf_data
        consumed.add(address)
        if address == DROM:
            # espflash writes the linked ELF SHA-256 into esp_app_desc_t.
            elf_data = elf_data[:144] + hashlib.sha256(elf).digest() + elf_data[176:]
        assert image_data[:len(elf_data)] == elf_data and not any(image_data[len(elf_data):])
        if address in (DROM, IROM):
            assert (offset & 0xFFFF) == (address & 0xFFFF)
    assert consumed == {address for address, payload in loaded.items() if payload}


class Decoder(ctypes.Structure):
    _fields_ = [
        ("crc", ctypes.c_uint32), ("received_crc", ctypes.c_uint32),
        ("length", ctypes.c_uint16), ("header", ctypes.c_uint8 * 6), ("state", ctypes.c_uint8),
    ]


def frame(op, request, payload=b"", *, version=1, claimed=None):
    raw = nrios.HEADER.pack(version, op, request, len(payload) if claimed is None else claimed)
    raw += payload
    wire = bytearray([nrios.FLAG])
    for byte in raw + nrios.crc(raw):
        if byte in (nrios.FLAG, nrios.ESC):
            wire.extend((nrios.ESC, byte ^ 0x20))
        else:
            wire.append(byte)
    wire.append(nrios.FLAG)
    return bytes(wire)


def exercise_decoder(cc, working, architecture=13):
    lib = working / "probe.so"
    subprocess.run([cc, "-std=c99", "-shared", "-fPIC", "-Wall", "-Wextra", "-Werror",
                    str(ROOT / "ports/common/serial_probe.c"), "-o", str(lib)], check=True)
    feed = ctypes.CDLL(str(lib)).nrios_probe_feed
    feed.argtypes = [ctypes.POINTER(Decoder), ctypes.c_uint8, ctypes.c_uint8, ctypes.POINTER(ctypes.c_uint8)]
    feed.restype = ctypes.c_size_t
    context = Decoder()
    wire = (ctypes.c_uint8 * 66)()
    host = nrios.Decoder()

    def reply(request):
        result = []
        for byte in request:
            n = feed(ctypes.byref(context), architecture, byte, wire)
            assert n <= len(wire)
            result += list(host.feed(bytes(wire[:n])))
        return result

    info = b"\0" + nrios.INFO.pack(architecture, 0, 0, 0, 0, 0, 0, 0)
    valid = frame(1, 0x7E7D)
    assert reply(b"boot noise" + valid) == [(1, 0x81, 0x7E7D, info)]
    assert reply(frame(1, 2, version=9)) == [(1, 0x81, 2, b"\x01")]
    assert reply(frame(1, 3, b"nonempty")) == [(1, 0x81, 3, b"\x03")]
    for op, payload in ((2, b""), (3, b"\x7e\x7d" * 1082), (4, bytes(4)), (5, bytes(4))):
        assert reply(frame(op, 4, payload)) == [(1, op | 0x80, 4, b"\x03")]
    assert reply(frame(3, 5, b"x" * 2165)) == []
    assert reply(frame(0x81, 6)) == []
    assert reply(frame(1, 7, b"x", claimed=0)) == []
    assert reply(frame(1, 8, claimed=0xFFFF)) == []
    corrupt = bytearray(frame(1, 9))
    corrupt[1] ^= 0x01
    assert reply(corrupt) == []
    assert reply(b"\x7e\x7d\x21\x7e" + valid[:-3]) == []
    assert reply(valid) == [(1, 0x81, 0x7E7D, info)]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    out = ROOT / "build/esp32s2-probe"
    parser.add_argument("--elf", type=Path, default=out / "probe.elf")
    parser.add_argument("--image", type=Path, default=out / "probe.bin")
    parser.add_argument("--cc", default="cc")
    args = parser.parse_args()
    inspect_artifacts(args.elf.read_bytes(), args.image.read_bytes())
    with tempfile.TemporaryDirectory(prefix="nrios-s2-probe-") as directory:
        exercise_decoder(args.cc, Path(directory))
    print("PASS ESP32-S2: linked ELF, chip and image checksums, partitions, host-tested serial framing")
