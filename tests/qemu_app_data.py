#!/usr/bin/env python3
"""Exercise per-revision app-owned data with real native ESP32 code."""
import argparse
import shutil
import struct
import subprocess
import tempfile
from pathlib import Path

from qemu_autostart import session
from qemu_scheduler import ROOT, nrios


def build(work, architecture, name, ident, version=1, flag="INITIAL=123"):
    elf, package = work / f"{name}.elf", work / f"{name}.nra"
    subprocess.run(
        ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc", "-mabi=ilp32",
         "-Os", "-ffreestanding", "-fPIC", "-mno-relax", "-nostdlib", "-fuse-ld=lld",
         "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", "-Isdk",
         f"-D{flag}", "examples/app_data.c", "-o", str(elf)],
        cwd=ROOT, check=True,
    )
    nrios.pack(argparse.Namespace(elf=elf, output=package, id=ident, version=version,
                                  name=name, architecture=architecture, stack=512))
    return package.read_bytes()


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="native-app-data-") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        arch = {"esp32c3": 1, "esp32c6": 5}[args.model]
        a = build(work, arch, "Owner A", 61)
        b = build(work, arch, "Owner B", 62, flag="INITIAL=456")
        unreadable = build(work, arch, "Reader", 61, version=2, flag="READ_ONLY")
        quota = build(work, arch, "Quota", 61, version=3, flag="TEST_QUOTA")
        probe = build(work, arch, "Unavailable", 61, flag="EXPECT_UNAVAILABLE")
        first, second = struct.pack("<I", 61), struct.pack("<I", 62)

        def run(request, ident, event):
            reply = request(5, ident)
            assert len(reply) == 9, reply
            assert struct.unpack_from("<iBI", reply) == (0, 1, event), reply

        with session(args, flash) as request:
            assert request(48) == bytes([4, 4])
            request(3, a)
            request(3, b)
            run(request, first, 123)
            run(request, second, 456)

        with session(args, flash) as request:
            run(request, first, 123)
            run(request, second, 456)
            request(3, unreadable)
            run(request, first, 601)
            run(request, second, 456)
            request(4, first)
            request(3, unreadable)
            run(request, first, 601)
            request(3, quota)
            run(request, first, 602)
            run(request, second, 456)

        if args.check_legacy:
            flash = work / "legacy.bin"
            shutil.copyfile(args.image, flash)
            csv, table = work / "legacy.csv", work / "legacy-table.bin"
            csv.write_text("\n".join(line for line in (ROOT / "firmware/partitions.csv").read_text().splitlines()
                                    if not line.startswith("nrios-data,")) + "\n")
            subprocess.run([args.espflash, "partition-table", "--to-binary", "--skip-update-check",
                            "--output", str(table), str(csv)], check=True)
            with flash.open("r+b") as image:
                image.seek(0x8000)
                image.write(table.read_bytes().ljust(4096, b"\xff"))
            with session(args, flash) as request:
                try:
                    request(48)
                except nrios.DeviceStatus as error:
                    assert error.status == 6, error.status
                else:
                    raise AssertionError("data was enabled without a partition")
                request(3, probe)
                run(request, first, 600)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--espflash", default="espflash")
    parser.add_argument("--check-legacy", action="store_true")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: native app data, isolation by exact revision, reboot and write quota")
