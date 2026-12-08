#!/usr/bin/env python3
"""Check bounded opt-in native fault restart on three RV32 emulator profiles."""
import argparse
from pathlib import Path
import struct
import subprocess
import tempfile
import time

from riscv_kernel_features import ROOT, boot, fixture, nrios, parse


def wait_terminal(request, app_id):
    deadline = time.monotonic() + 4
    while True:
        task = parse(request(9))[1][app_id]
        if task[0] != 1:
            return task
        assert time.monotonic() < deadline, task
        time.sleep(0.005)


def assemble(work, arch):
    elf, package = work / "recovery.elf", work / "recovery.nra"
    subprocess.run(
        ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc", "-mabi=ilp32",
         "-Os", "-ffreestanding", "-fPIC", "-mno-relax", "-nostdlib", "-fuse-ld=lld",
         "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", "examples/recovery.S", "-o", str(elf)],
        cwd=ROOT, check=True,
    )
    nrios.pack(argparse.Namespace(elf=elf, output=package, id=41, name="Recovery",
                                  version=1, stack=512, architecture=arch))
    return package.read_bytes()


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="rv32-recovery-") as directory:
        work = Path(directory)
        arch = {"esp32c3": 1, "esp32c6": 5, "virt": 11}[args.model]
        crashing = assemble(work, arch)
        healthy = fixture(work, arch, "healthy", 42)
        budget_task = fixture(work, arch, "spin", 42)
        with boot(args, work) as request:
            assert request(33) == bytes([3])
            assert request(35) == bytes([1])
            assert request(34) == bytes([0])
            request(3, crashing)
            request(3, healthy)
            first, second = struct.pack("<I", 41), struct.pack("<I", 42)
            try:
                request(33, first + bytes([1, 4]))
            except nrios.DeviceStatus as error:
                assert error.status == 3, error.status
            else:
                raise AssertionError("excessive fault restart limit accepted")
            assert request(34) == bytes([0])

            assert nrios.receive_package(request, 41) == crashing
            assert nrios.receive_package(request, 42) == healthy
            first_chunk = request(35, second + struct.pack("<H", 0))
            assert first_chunk[0:2] == struct.pack("<H", len(healthy))
            changed = False

            def replace_during_export(op, data):
                nonlocal changed
                reply = request(op, data)
                if not changed:
                    request(3, budget_task)
                    changed = True
                return reply

            try:
                nrios.receive_package(replace_during_export, 42)
            except ValueError as error:
                assert "changed during export" in str(error), error
            else:
                raise AssertionError("export accepted a mixed revision")
            request(3, healthy)
            try:
                request(35, second + struct.pack("<H", len(healthy)))
            except nrios.DeviceStatus as error:
                assert error.status == 3, error.status
            else:
                raise AssertionError("accepted offset past export data")

            request(33, first + bytes([4, 2]))
            request(33, second + bytes([1, 2]))
            assert wait_terminal(request, 41)[0] == 3, "the stack fixture should always trap"
            assert wait_terminal(request, 42)[:2] == (2, 102)
            counters = {ident: (limit, used) for ident, limit, used in struct.iter_unpack("<IBB", request(34)[1:])}
            assert counters == {41: (2, 2), 42: (2, 0)}, counters
            crashes = tuple(nrios.CRASH_RECORD.iter_unpack(request(30)[1:]))
            assert [entry[0] for entry in crashes] == [3, 2, 1], crashes
            assert all(entry[1] == 41 and entry[-1] == 4 for entry in crashes), crashes

            request(3, budget_task)
            request(33, second + bytes([1, 2]))
            assert wait_terminal(request, 42)[0] == 5
            assert struct.pack("<IBB", 42, 2, 0) in request(34)[1:]
            assert tuple(nrios.CRASH_RECORD.iter_unpack(request(30)[1:]))[0][-1] == 2

            # Ordinary starts remain single-attempt, with no inherited recovery policy.
            request(10, first)
            assert wait_terminal(request, 41)[0] == 3
            assert struct.pack("<IBB", 41, 0, 0) in request(34)[1:]
            assert tuple(nrios.CRASH_RECORD.iter_unpack(request(30)[1:]))[0][0] == 5


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=["esp32c3", "esp32c6", "virt"], required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: bounded fault retries, clean stack, independent peer, budget exclusion and exact package export")
