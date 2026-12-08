#!/usr/bin/env python3
"""Check that application pin leases are exclusive and released by the kernel."""
import argparse
from pathlib import Path
import struct
import subprocess
import tempfile
import time

from riscv_kernel_features import ROOT, boot, nrios, parse


def fixture(work, arch, role, app_id, pin=10):
    name = role if pin == 10 else f"{role}{pin}"
    elf, package = work / f"{name}.elf", work / f"{name}.nra"
    subprocess.run(
        ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc", "-mabi=ilp32",
         "-Os", "-ffreestanding", "-fPIC", "-mno-relax", "-nostdlib", "-fuse-ld=lld",
         "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", "-Isdk",
         f"-D{role}", f"-DLEASE_PIN={pin}u", "examples/pin_lease.c", "-o", str(elf)], cwd=ROOT, check=True,
    )
    nrios.pack(argparse.Namespace(elf=elf, output=package, id=app_id, name=name,
                                  version=1, stack=512, architecture=arch))
    return package.read_bytes()


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="pin-leases-") as directory:
        work = Path(directory)
        arch = {"esp32c3": 1, "esp32c6": 5}[args.model]
        holder = fixture(work, arch, "PIN_HOLD", 51)
        conflict = fixture(work, arch, "PIN_CONFLICT", 52)
        healthy = fixture(work, arch, "PIN_NORMAL", 52)
        fault = fixture(work, arch, "PIN_FAULT", 51)
        first, second = struct.pack("<I", 51), struct.pack("<I", 52)
        with boot(args, work) as request:
            def owner(target=10):
                data = request(39)
                assert data[0] == 1 and len(data) == 2 + 6 * data[1], data
                return dict((pin, (kind, app)) for pin, kind, app in struct.iter_unpack("<BBI", data[2:]))[target]

            def deny(op, payload, expected):
                try:
                    request(op, payload)
                except nrios.DeviceStatus as error:
                    assert error.status == expected, error.status
                else:
                    raise AssertionError(f"operation {op} should fail with {expected}")

            assert owner() == (0, 0)
            request(3, holder)
            request(3, conflict)

            # A persistent management pin is not claimable by the application.
            request(7, bytes([10, 2, 0, 0]))
            assert owner() == (1, 0)
            assert struct.unpack_from("<i", request(5, first))[0] == 11
            request(7, bytes([10, 0, 0, 0]))
            if args.model == "esp32c3":
                request(16, bytes([128]))
                assert owner() == (2, 0)
                assert struct.unpack_from("<i", request(5, first))[0] == 11
                request(7, bytes([10, 0, 0, 0]))

            request(10, first)
            deadline = time.monotonic() + 3
            while owner() != (3, 51):
                assert time.monotonic() < deadline
            assert parse(request(31, first))[1][51][0] == 6
            assert owner() == (3, 51)
            deny(7, bytes([10, 2, 0, 0]), 10)
            if args.model == "esp32c3":
                deny(16, bytes([128]), 10)
            assert struct.unpack_from("<iBI", request(5, second))[1:] == (1, 5202)
            assert owner() == (3, 51)
            request(11, first)
            assert owner() == (0, 0)

            request(3, fault)
            deny(5, first, 11)
            assert owner() == (0, 0)
            request(3, healthy)
            assert struct.unpack_from("<iBI", request(5, second))[1:] == (1, 5404)
            assert owner() == (0, 0)

            # Budget exhaustion also releases the lease without a host stop.
            request(3, holder)
            deny(5, first, 11)
            assert parse(request(9))[1][51][0] == 5
            assert owner() == (0, 0)
            request(7, bytes([10, 2, 1, 0]))
            assert owner() == (1, 0)

            if args.model == "esp32c3":
                adc_holder = fixture(work, arch, "PIN_HOLD", 51, pin=3)
                request(3, adc_holder)
                request(10, first)
                deadline = time.monotonic() + 3
                while owner(3) != (3, 51):
                    assert time.monotonic() < deadline
                request(31, first)
                deny(18, b"", 10)
                request(11, first)
                assert owner(3) == (0, 0)
                # The corresponding ADC operation is available again, but
                # QEMU does not model completion of the conversion.
                deny(18, b"", 19)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: exclusive claims, host/peer/module conflicts, pause, and cleanup on stop, exit, fault and timeout")
