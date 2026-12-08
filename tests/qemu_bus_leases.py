#!/usr/bin/env python3
"""Exercise native I²C addresses and the fixed SPI chip select in ESP QEMU."""
import argparse
from pathlib import Path
import struct
import subprocess
import tempfile
import time

from riscv_kernel_features import ROOT, boot, nrios, parse


def fixture(work, arch, role, app_id, sensor=0x76):
    name = role if sensor == 0x76 else f"{role}{sensor:02x}"
    elf, package = work / f"{name}.elf", work / f"{name}.nra"
    subprocess.run(
        ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc", "-mabi=ilp32",
         "-Os", "-ffreestanding", "-fPIC", "-mno-relax", "-nostdlib", "-fuse-ld=lld",
         "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", "-Isdk",
         f"-D{role}", f"-DSENSOR={sensor}", "examples/bus_lease.c", "-o", str(elf)], cwd=ROOT, check=True,
    )
    nrios.pack(argparse.Namespace(elf=elf, output=package, id=app_id, name=name,
                                  version=1, stack=512, architecture=arch))
    return package.read_bytes()


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="bus-leases-") as directory:
        work = Path(directory)
        arch = {"esp32c3": 1, "esp32c6": 5}[args.model]
        holder, peer, healthy, fault = (fixture(work, arch, role, ident)
            for role, ident in [("BUS_HOLD", 61), ("BUS_PEER", 62), ("BUS_NORMAL", 62), ("BUS_FAULT", 61)])
        throttle = fixture(work, arch, "BUS_THROTTLE", 61)
        first, second = struct.pack("<I", 61), struct.pack("<I", 62)
        with boot(args, work) as request:
            def owners():
                data = request(40)
                assert data[:2] == bytes([1, 4]) and len(data) == 3 + 6 * data[2], data
                return {(bus, endpoint): app for bus, endpoint, app in struct.iter_unpack("<BBI", data[3:])}

            def deny(op, payload, expected):
                try:
                    request(op, payload)
                except nrios.DeviceStatus as error:
                    assert error.status in expected, error.status
                else:
                    raise AssertionError(f"operation {op} should fail with {expected}")

            assert owners() == {}
            request(3, holder)
            request(3, peer)
            request(10, first)
            deadline = time.monotonic() + 3
            while len(owners()) != 2:
                assert time.monotonic() < deadline
            assert parse(request(31, first))[1][61][0] == 6
            assert owners() == {(1, 0x76): 61, (2, 0): 61}
            deny(14, bytes([0x76, 1, 1, 0xd0]), (29,))
            deny(24, bytes([0x76]), (29,))
            deny(22, bytes([3, 0xab]), (29,))
            deny(14, bytes([0x51, 1, 1, 0]), (16, 17))
            assert struct.unpack_from("<iBI", request(5, second))[1:] == (1, 6202)
            assert owners() == {(1, 0x76): 61, (2, 0): 61}
            request(11, first)
            assert owners() == {}

            request(3, fault)
            deny(5, first, (11,))
            assert owners() == {}
            request(3, healthy)
            assert struct.unpack_from("<iBI", request(5, second))[1:] == (1, 6404)
            assert owners() == {}
            assert request(22, bytes([3, 0xab])) == bytes([0])

            request(3, holder)
            deny(5, first, (11,))
            assert parse(request(9))[1][61][0] == 5
            assert owners() == {}

            request(3, throttle)
            deny(5, first, (11,))
            assert parse(request(9))[1][61][0] == 5
            assert owners() == {}, "I/O quota exhaustion must release both claims"


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: I²C address sharing, SPI exclusivity, native transfers and lease cleanup")
