#!/usr/bin/env python3
"""Prove relocated symbols for one of two installed apps on disposable flash."""
import argparse
import os
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile

from qemu_lifecycle import ROOT, boot


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="native-app-debug-", dir=ROOT / "build") as directory:
        work = Path(directory)
        fixture = ROOT / "build/qemu-app-debug" / args.model
        flash = work / "flash.bin"
        shutil.copyfile(fixture / "nrios.bin", flash)
        env = {
            **os.environ,
            "CARGO_PROFILE_RELEASE_LTO": "thin",
            "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8",
            "NRIOS_NATIVE_DEBUG_GDB": args.gdb,
            "NRIOS_NATIVE_DEBUG_ELF": str(fixture / "nrios.elf"),
            "NRIOS_NATIVE_DEBUG_MODEL": args.model,
            "NRIOS_NATIVE_DEBUG_ROOT": str(work),
        }
        subprocess.run(["cargo", "test", "--locked", "--release", "-p", "nrios-studio", "--no-run"],
                       cwd=ROOT, env=env, check=True)
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            gdb = reserve.getsockname()[1]
        with boot(args.qemu, flash, args.model, debugger_port=gdb) as uart:
            subprocess.run(
                ["cargo", "test", "--locked", "--release", "-p", "nrios-studio",
                 "qemu_native_app_source_breakpoint", "--", "--ignored", "--nocapture"],
                cwd=ROOT, check=True,
                env={**env, "NRIOS_NATIVE_DEBUG_PORT": str(gdb), "NRIOS_NATIVE_DEBUG_SERIAL": str(uart)},
            )
    print(f"PASS {args.model}: byte-verified native app breakpoint in a second slot; both apps still run")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=["esp32c3", "esp32c6"], required=True)
    parser.add_argument("--qemu", required=True)
    parser.add_argument("--gdb", default="gdb-multiarch")
    exercise(parser.parse_args())
