#!/usr/bin/env python3
"""Verify managed module preferences and saved-address routing on ESP QEMU."""
import argparse
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time

from qemu_autostart import session
from qemu_bus_leases import fixture
from qemu_scheduler import ROOT, nrios, parse


def record(flags, bme, ssd, generation):
    return struct.pack("<BBBBI", flags, bme, ssd, 0, generation)


def deny(request, op, data, statuses):
    try:
        request(op, data)
    except nrios.DeviceStatus as error:
        assert error.status in statuses, error.status
    else:
        raise AssertionError(f"operation {op} should fail with one of {statuses}")


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="module-prefs-") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        arch = 1 if args.model == "esp32c3" else 5
        app = fixture(work, arch, "BUS_HOLD", 61)
        display_app = fixture(work, arch, "BUS_HOLD", 61, sensor=0x3c)
        holder = struct.pack("<I", 61)
        display = bytes([1, 0]) + b"A"
        with session(args, flash) as request:
            assert request(41) == record(3, 0x76, 0x3c, 0)
            deny(request, 42, bytes([4, 0x77, 0x3d]), (3,))
            deny(request, 42, bytes([1, 0x75, 0x3d]), (3,))
            assert request(41) == record(3, 0x76, 0x3c, 0)
            assert request(42, bytes([1, 0x77, 0x3d])) == record(1, 0x77, 0x3d, 1)
            assert request(42, bytes([1, 0x77, 0x3d])) == record(1, 0x77, 0x3d, 1)
            request(3, app)
        with session(args, flash) as request:
            assert request(41) == record(1, 0x77, 0x3d, 1)
            deny(request, 44, display, (30,))
            deny(request, 26, bytes([0x3c]) + display, (16, 17, 24))
            request(10, holder)
            deadline = time.monotonic() + 3
            while request(40)[2] != 2:
                assert time.monotonic() < deadline
            assert parse(request(31, holder))[1][61][0] == 6
            deny(request, 24, bytes([0x76]), (29,))
            deny(request, 43, b"", (16, 17))
            assert request(42, bytes([3, 0x76, 0x3d])) == record(3, 0x76, 0x3d, 2)
            deny(request, 43, b"", (29,))
            deny(request, 44, display, (16, 17, 24))
            request(11, holder)
            assert request(41) == record(3, 0x76, 0x3d, 2)
            request(3, display_app)
            request(10, holder)
            deadline = time.monotonic() + 3
            while request(40)[2] != 2:
                assert time.monotonic() < deadline
            assert parse(request(31, holder))[1][61][0] == 6
            deny(request, 26, bytes([0x3c]) + display, (29,))
            deny(request, 44, display, (16, 17, 24))
            assert request(42, bytes([3, 0x76, 0x3c])) == record(3, 0x76, 0x3c, 3)
            deny(request, 44, display, (29,))
            request(11, holder)
        with session(args, flash) as request:
            assert request(41) == record(3, 0x76, 0x3c, 3)
            deny(request, 43, b"", (16, 17))

        # Damaged preference records must not disable explicit module access.
        with flash.open("r+b") as image:
            for offset in (0x118000, 0x119000):
                image.seek(offset)
                image.write(bytes(16))
        with session(args, flash) as request:
            deny(request, 41, b"", (6,))
            deny(request, 43, b"", (6,))
            deny(request, 24, bytes([0x76]), (16, 17))


def check_legacy(args):
    with tempfile.TemporaryDirectory(prefix="module-prefs-legacy-") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        csv, table = work / "legacy.csv", work / "legacy.bin"
        csv.write_text("\n".join(line for line in (ROOT / "firmware/partitions.csv").read_text().splitlines()
                                 if not line.startswith("nrios-module,")) + "\n")
        subprocess.run(["espflash", "partition-table", "--to-binary", "--skip-update-check",
                         "--output", str(table), str(csv)], check=True)
        with flash.open("r+b") as image:
            image.seek(0x8000)
            image.write(table.read_bytes().ljust(4096, b"\xff"))
        with session(args, flash) as request:
            deny(request, 41, b"", (6,))
            deny(request, 44, bytes([1, 0]) + b"A", (6,))
            deny(request, 24, bytes([0x76]), (16, 17))
    print(f"PASS {args.model}: legacy partition layout retains explicit module commands")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--check-legacy", action="store_true")
    args = parser.parse_args()
    exercise(args)
    if args.check_legacy:
        check_legacy(args)
    print(f"PASS {args.model}: persistence, idempotency, disabled modules, lease-aware routing and corruption fallback")
