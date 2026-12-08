#!/usr/bin/env python3
"""Check sampled app stack depth and the Studio Resources view on C3/C6."""
from argparse import ArgumentParser
import os
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile
import time
from types import SimpleNamespace
from unittest import TestCase

from qemu_lifecycle import ROOT, boot, cli, nrios

ROW = struct.Struct("<IIBBHH")


def fixture(directory, arch, app_id, depth):
    path = directory / f"stack-{app_id}.S"
    elf = path.with_suffix(".elf")
    package = path.with_suffix(".nra")
    path.write_text(
        ".section .text.nrios_app_main,\"ax\"\n"
        ".globl nrios_app_main\n"
        "nrios_app_main:\n"
        f"  addi sp, sp, -{depth}\n"
        "  li a7, 3\n"
        "  ecall\n"
        "1: j 1b\n"
    )
    subprocess.run(
        ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc",
         "-mabi=ilp32", "-nostdlib", "-fuse-ld=lld",
         "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", str(path), "-o", str(elf)],
        cwd=ROOT, check=True,
    )
    nrios.pack(SimpleNamespace(elf=elf, output=package, id=app_id, name=f"Depth {depth}",
                               version=1, stack=512, architecture=arch))
    return package.read_bytes()


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="stack-usage-", dir=ROOT / "build") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        arch = 1 if args.model == "esp32c3" else 5
        a, b, replacement = (fixture(work, arch, app_id, depth) for app_id, depth in
                             [(21, 256), (22, 80), (23, 0)])
        def ident(value):
            return struct.pack("<I", value)

        with boot(args.qemu, flash, args.model) as port:
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                def request(op, body=b""):
                    return nrios.transact(fd, op, body, 3.0)

                def rows():
                    data = request(55)
                    assert data[0] == 1 and len(data) == 2 + data[1] * ROW.size
                    return {row[0]: row[1:] for row in ROW.iter_unpack(data[2:])}

                def wait(expected):
                    deadline = time.monotonic() + 2
                    state = rows()
                    while not all(k in state and state[k][-1] == depth for k, depth in expected.items()):
                        assert time.monotonic() < deadline, state
                        state = rows()
                    return state

                assert rows() == {}
                with TestCase().assertRaises(nrios.DeviceStatus) as failure:
                    request(55, b"x")
                assert failure.exception.status == 3
                for package in (a, b):
                    request(3, package)
                request(10, ident(21))
                request(10, ident(22))
                shared = wait({21: 256, 22: 80})
                assert shared == {21: (1, 0, 0, 2048, 256), 22: (1, 0, 0, 2048, 80)}
                for app_id in (21, 22):
                    request(31, ident(app_id))
                assert rows() == {21: (1, 1, 0, 2048, 256), 22: (1, 1, 0, 2048, 80)}

            outcome = cli(port, "stack-usage")
            assert outcome["method"] == "sampled_stack_pointer_lower_bound"
            assert {row["app_id"]: row["sampled_depth_bytes"] for row in outcome["tasks"]} == {21: 256, 22: 80}
            if args.studio_client:
                subprocess.run(
                    ["cargo", "test", "--locked", "-p", "nrios-studio",
                     "stack_usage_studio_qemu", "--", "--ignored"],
                    cwd=ROOT, env={**os.environ, "NRIOS_TEST_PORT": str(port)}, check=True,
                )

            with nrios.connection(endpoint) as fd:
                request(11, ident(21))
                assert set(rows()) == {22}
                request(4, ident(21))
                request(3, replacement)
                request(10, ident(23))
                current = wait({22: 80, 23: 0})
                assert current[23] == (1, 0, 0, 2048, 0)
                request(11, ident(23))
                request(11, ident(22))
                assert rows() == {}
        with boot(args.qemu, flash, args.model) as port:
            assert cli(port, "stack-usage")["tasks"] == []
        if args.legacy:
            shutil.copyfile(args.legacy, flash)
            with boot(args.qemu, flash, args.model) as port:
                endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
                with nrios.connection(endpoint) as fd:
                    with TestCase().assertRaises(nrios.DeviceStatus) as failure:
                        nrios.transact(fd, 55, b"", 3.0)
                    assert failure.exception.status == 2
    print(f"PASS {args.model}: independent sampled depths, pause, release, reused slot and reboot")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=("esp32c3", "esp32c6"), required=True)
    parser.add_argument("--qemu", required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--studio-client", action="store_true")
    parser.add_argument("--legacy", type=Path, help="older firmware that does not implement stack usage")
    exercise(parser.parse_args())
