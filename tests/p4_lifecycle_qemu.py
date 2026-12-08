#!/usr/bin/env python3
"""Exercise two independently installed, exactly allowlisted P4 QEMU fixtures."""
import argparse
from pathlib import Path
import shutil
import struct
import tempfile

from p4_probe_qemu import ROOT, boot_probe, nrios
from p4_storage_qemu import BASE, END, entries, exchange


def package(ident, version, name, value, *, stack=64, entry=0, syscall=2):
    code = struct.pack("<IIII", (value << 20) | 0x513, (syscall << 20) | 0x893, 0x73, 0)
    header = struct.pack("<4sHHIIHHHH16s", b"NRA1", 12, 1, ident, version, len(code),
                         entry, stack, 0, name.encode("ascii")) + nrios.crc(code)
    return header + nrios.crc(header) + code


def run(port, ident, value):
    out = exchange(port, 5, struct.pack("<I", ident))
    assert struct.unpack("<iB", out) == (value, 0), out


def exercise(qemu, image):
    first = package(10, 1, "First", 42)
    peer = package(20, 1, "Peer", 67)
    update = package(10, 2, "First", 43)
    id_a, id_b = struct.pack("<I", 10), struct.pack("<I", 20)
    with tempfile.TemporaryDirectory(prefix="nrios-p4-lifecycle-") as directory:
        flash = Path(directory) / "flash.bin"
        shutil.copyfile(image, flash)
        with boot_probe(qemu, flash) as (port, info):
            assert info["abi"] == info["slots"] == info["app_store_bytes"] == 0, info
            exchange(port, 5, id_a, expected=8)
            exchange(port, 3, peer)
            # All have internally consistent CRCs. Only exact known content
            # and metadata are executable, even when present in the journal.
            for changed in (
                package(10, 1, "First", 41),
                package(10, 1, "First", 42, syscall=4),
                package(10, 1, "Firstx", 42),
                package(10, 1, "First", 42, entry=4),
                package(10, 1, "First", 42, stack=80),
                package(10, 9, "First", 42),
            ):
                exchange(port, 3, changed)
                exchange(port, 5, id_a, expected=18)
                run(port, 20, 67)
                exchange(port, 4, id_a)

            exchange(port, 3, first)
            assert entries(port) == {10: 1, 20: 1}
            run(port, 10, 42)
            run(port, 20, 67)
            exchange(port, 10, id_a, expected=3)  # No asynchronous app start.
            exchange(port, 3, update)
            exchange(port, 3, first, expected=14)
            run(port, 10, 43)
            run(port, 20, 67)
        with boot_probe(qemu, flash) as (port, _):
            assert entries(port) == {10: 2, 20: 1}
            run(port, 20, 67)
            run(port, 10, 43)
            exchange(port, 4, id_a)
            exchange(port, 5, id_a, expected=8)
            run(port, 20, 67)
        with boot_probe(qemu, flash) as (port, _):
            assert entries(port) == {20: 1}
            run(port, 20, 67)
            exchange(port, 4, id_b)
            exchange(port, 5, id_b, expected=8)
        end = flash.read_bytes()
        original = image.read_bytes()
        assert end[:BASE] == original[:BASE] and end[END:] == original[END:]
    print("PASS ESP32-P4 trial: two exact native apps, update/reboot, peer preservation, tampering rejected")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32p4-lifecycle.bin")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args.qemu, args.image)
