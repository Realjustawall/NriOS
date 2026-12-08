#!/usr/bin/env python3
"""Exercise Studio source controls against a local disposable QEMU GDB stub."""

from contextlib import contextmanager
import argparse
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
FIXTURE = ROOT / "examples/debugger_source_fixture.c"


def compile_fixture(directory):
    start = directory / "start.S"
    start.write_text("""
.section .text.init,"ax"
.global _start
_start:
    li sp, 0x80010000
    call debug_fixture
1:  j 1b
""")
    elf = directory / "source-debug.elf"
    subprocess.run([
        "clang", "--target=riscv32-unknown-none-elf", "-march=rv32imac", "-mabi=ilp32",
        "-nostdlib", "-ffreestanding", "-fuse-ld=lld", "-O0", "-g",
        "-Wl,--no-relax,-Ttext=0x80000000,-e,_start", str(start), str(FIXTURE), "-o", str(elf),
    ], cwd=ROOT, check=True)
    return elf


@contextmanager
def local_qemu(qemu, options):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    command = [qemu, *options, "-gdb", f"tcp:127.0.0.1:{port}", "-S",
               "-display", "none", "-serial", "none", "-monitor", "none"]
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as log:
        proc = subprocess.Popen(command, stdout=log, stderr=log)
        try:
            # Do not connect a probe to the stub; GDB is the only client.
            time.sleep(0.35)
            assert proc.poll() is None, "QEMU failed before debugger attach"
            yield port
        except BaseException:
            log.seek(0)
            print(log.read())
            raise
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait(timeout=4)


def exercise(args):
    with tempfile.TemporaryDirectory(dir=ROOT / "build", prefix="source-debug-") as dirname:
        directory = Path(dirname)
        if args.model == "virt":
            elf = compile_fixture(directory)
            options = ["-M", "virt", "-bios", "none", "-kernel", str(elf)]
            source = FIXTURE
            first = next(i for i, line in enumerate(source.read_text().splitlines(), 1)
                         if "DEBUG_BREAK_FIRST" in line)
        else:
            assert args.image and args.elf
            flash = directory / "flash.bin"
            shutil.copyfile(args.image, flash)
            elf = args.elf.resolve()
            options = ["-M", args.model, "-drive", f"file={flash},if=mtd,format=raw"]
            source = ROOT / "firmware/src/main.rs"
            first = next(i for i, line in enumerate(source.read_text().splitlines(), 1)
                         if "if let Some(registry) = &device.autostart {" in line)
        with local_qemu(args.qemu, options) as port:
            env = {
                **os.environ,
                "CARGO_PROFILE_RELEASE_LTO": "thin",
                "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8",
                "NRIOS_GDB_TEST_PORT": str(port),
                "NRIOS_GDB_TEST_ELF": str(elf),
                "NRIOS_GDB_TEST_SOURCE": str(source.relative_to(ROOT)),
                "NRIOS_GDB_TEST_LINE": str(first),
                "NRIOS_GDB_TEST_PROGRAM": args.gdb,
                "NRIOS_GDB_TEST_MODEL": args.model,
            }
            subprocess.run(
                ["cargo", "test", "--locked", "--release", "-p", "nrios-studio",
                 "native_debugger_source_controls", "--", "--ignored", "--nocapture"],
                cwd=ROOT, env=env, check=True,
            )
    print(f"PASS {args.model}: loopback GDB breakpoint and paused source")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", required=True)
    parser.add_argument("--gdb", default="gdb-multiarch")
    parser.add_argument("--model", default="virt", choices=["virt", "esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path)
    parser.add_argument("--elf", type=Path)
    exercise(parser.parse_args())
