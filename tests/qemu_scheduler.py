#!/usr/bin/env python3
"""Verify time slicing, fault reports, and bounded execution on ESP32-C3/C6."""

from argparse import ArgumentParser
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
from unittest import TestCase

from qemu_lifecycle import ROOT, boot

sys.path.insert(0, str(ROOT / "tools"))
import nrios

TASK = struct.Struct("<IBiIIIHBI")


def fixtures(directory, architecture, *, measure_stack=False):
    for name, define, app_id in [("spin-a", "TASK_SPIN", 21), ("spin-b", "TASK_SPIN", 22), ("fault", "TASK_FAULT", 22)]:
        elf = directory / f"{name}.elf"
        package = directory / f"{name}.nra"
        probe_define = [f"-DTASK_STACK_PROBE={160 if app_id == 21 else 96}"] if measure_stack else []
        subprocess.run(
            ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc", "-mabi=ilp32", "-Os",
             "-ffreestanding", "-fPIC", "-mno-relax", "-nostdlib", "-fuse-ld=lld",
             "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", "-Isdk", f"-D{define}", *probe_define,
             "examples/task.c", "-o", str(elf)],
            cwd=ROOT, check=True,
        )
        nrios.pack(SimpleNamespace(elf=elf, output=package, id=app_id, name=name, version=1, stack=512, architecture=architecture))
        yield package.read_bytes()


def parse(data):
    count, isolated = data[:2]
    assert len(data) == 2 + count * TASK.size, data
    return isolated, {item[0]: item[1:] for item in TASK.iter_unpack(data[2:])}


def run(qemu, firmware, model="esp32c3", *, stack_probe=None):
    with tempfile.TemporaryDirectory(prefix="scheduler-", dir=ROOT / "build") as directory:
        directory = Path(directory)
        flash = directory / "flash.bin"
        shutil.copyfile(firmware, flash)
        spin_a, spin_b, fault = fixtures(
            directory, 1 if model == "esp32c3" else 5, measure_stack=stack_probe is not None,
        )
        with boot(qemu, flash, model, stack_probe=stack_probe) as port:
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                def request(op, body=b""):
                    return nrios.transact(fd, op, body, endpoint.timeout)

                def wait_for(predicate):
                    deadline = time.monotonic() + 3
                    while True:
                        _, state = parse(request(9))
                        if predicate(state):
                            return state
                        assert time.monotonic() < deadline, state
                        time.sleep(0.005)

                a, b = struct.pack("<I", 21), struct.pack("<I", 22)
                request(3, spin_a)
                request(3, spin_b)
                request(10, a)
                request(10, b)
                isolated, both = parse(request(9))
                assert both[21][0] == both[22][0] == 1, both
                progressed = wait_for(lambda state: state[21][5] > 0 and state[22][5] > 0)
                print(f"Two runnable tasks time-sliced; PMP mode flag {isolated}")
                if progressed[22][0] == 1:
                    try:
                        parse(request(11, b))
                    except nrios.DeviceStatus as error:
                        assert error.status == 8
                        assert parse(request(9))[1][22][0] == 5
                request(3, fault)
                request(10, b)
                results = wait_for(lambda state: state[22][0] == 3)
                assert results[22][2] == 2, results
                assert results[21][0] in (1, 5) and results[21][7] == 606, results
                wait_for(lambda state: state[21][0] == 5)
                assert request(2)[0] == 2
                print("Controlled fault is recorded, peer task progresses, and the runaway is stopped")

                # A fresh dispatch gives the bus failure its own scheduler budget.
                request(10, a)
                with TestCase().assertRaisesRegex(nrios.DeviceStatus, "I²C transaction timed out|I²C device did not acknowledge"):
                    request(24, b"\x76")
                recovered = wait_for(lambda state: state[21][5] > 0)
                assert recovered[21][0] in (1, 5), recovered


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-esp-riscv32")
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--model", choices=["esp32c3", "esp32c6"], default="esp32c3")
    args = parser.parse_args()
    run(args.qemu, args.image, args.model)
