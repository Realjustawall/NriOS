#!/usr/bin/env python3
"""Boot native RV32 apps and verify their weighted start and mailbox behavior."""
import argparse
from contextlib import contextmanager
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time

from qemu_scheduler import ROOT, boot as esp_boot, nrios, parse
from rp2350_riscv import boot as virt_boot


def fixture(work, arch, role, app_id):
    elf, package = work / f"{role}.elf", work / f"{role}.nra"
    flags, source = {
        "sender": (["-DIPC_SENDER"], "examples/mailbox.c"),
        "receiver": ([], "examples/mailbox.c"),
        "fault": (["-DTASK_FAULT"], "examples/task.c"),
        "spin": (["-DTASK_SPIN"], "examples/task.c"),
        "healthy": ([], "examples/counter.c"),
    }[role]
    subprocess.run(
        ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc", "-mabi=ilp32",
         "-Os", "-ffreestanding", "-fPIC", "-mno-relax", "-nostdlib", "-fuse-ld=lld",
         "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", "-Isdk",
         *flags, source, "-o", str(elf)],
        cwd=ROOT, check=True,
    )
    nrios.pack(argparse.Namespace(elf=elf, output=package, id=app_id, name=role,
                                  version=1, stack=512, architecture=arch))
    return package.read_bytes()


@contextmanager
def boot(args, work):
    if args.model == "virt":
        with virt_boot(args.qemu, args.image) as request:
            yield request
    else:
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        with esp_boot(args.qemu, flash, args.model, instruction_timing=True) as port:
            endpoint = argparse.Namespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                yield lambda op, body=b"": nrios.transact(fd, op, body, endpoint.timeout)


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="riscv-kernel-") as directory:
        work = Path(directory)
        arch = {"esp32c3": 1, "esp32c6": 5, "virt": 11}[args.model]
        sender, receiver = fixture(work, arch, "sender", 41), fixture(work, arch, "receiver", 42)
        fault, spin = fixture(work, arch, "fault", 41), fixture(work, arch, "spin", 42)
        healthy = fixture(work, arch, "healthy", 41)
        with boot(args, work) as request:
            assert request(29) == bytes([1, 4, 4])
            assert request(30) == b"\0"
            request(3, sender)
            request(3, receiver)
            for invalid in [0, 5, 255]:
                try:
                    request(29, struct.pack("<IB", 41, invalid))
                except nrios.DeviceStatus as error:
                    assert error.status == 3, error.status
                else:
                    raise AssertionError(f"accepted invalid weight {invalid}")
            assert parse(request(9))[1] == {}
            request(29, struct.pack("<IB", 41, 4))
            request(29, struct.pack("<IB", 42, 1))
            end = time.monotonic() + 4
            while True:
                _, tasks = parse(request(9))
                if all(task[0] != 1 for task in tasks.values()) and len(tasks) == 2:
                    assert all(task[:2] == (2, 0) for task in tasks.values()), tasks
                    assert (tasks[41][-1], tasks[42][-1]) == (4104, 4210), tasks
                    break
                assert time.monotonic() < end, tasks
                time.sleep(0.005)

            assert request(30) == b"\0"
            request(3, healthy)
            request(3, spin)
            one, two = struct.pack("<I", 41), struct.pack("<I", 42)
            request(10, two)
            paused = parse(request(31, two))[1][42]
            assert paused[0] == 6, paused
            for forbidden in (lambda: request(4, two), lambda: request(3, spin), lambda: request(10, two)):
                try:
                    forbidden()
                except nrios.DeviceStatus as error:
                    assert error.status == 12, error.status
                else:
                    raise AssertionError("a paused app must retain its live context and slot")
            assert struct.unpack("<iBI", request(5, one)) == (102, 1, 101)
            assert parse(request(9))[1][42] == paused
            assert parse(request(32, two))[1][42][0] == 1
            end = time.monotonic() + 4
            while parse(request(9))[1][42][0] == 1:
                assert time.monotonic() < end
                time.sleep(0.005)
            assert parse(request(9))[1][42][0] == 5
            request(3, fault)
            request(3, spin)
            for ident in (41, 41, 41, 42):
                try:
                    request(5, struct.pack("<I", ident))
                except nrios.DeviceStatus as error:
                    assert error.status == 11, error.status
                else:
                    raise AssertionError(f"app {ident} did not report a fault")
            history = request(30)
            assert history[0] == 3
            entries = tuple(nrios.CRASH_RECORD.iter_unpack(history[1:]))
            assert [entry[0] for entry in entries] == [5, 4, 3], entries
            assert [(e[1], e[-1]) for e in entries] == [(42, 2), (41, 4), (41, 4)], entries
            assert entries[0][4] == 64 and all(e[2] == 2 for e in entries[1:]), entries
            assert struct.unpack("<IBI", request(20)) == (42, 2, entries[0][3])
            assert request(2)[0] == 2

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=["esp32c3", "esp32c6", "virt"], required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: weights, FIFO IPC, pause/resume and crash history")
