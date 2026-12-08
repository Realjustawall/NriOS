#!/usr/bin/env python3
"""Build a multi-file native app, update it alongside a peer, and reboot QEMU."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from qemu_lifecycle import ROOT, boot


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="studio project test ", dir=ROOT / "build") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        env = {
            **os.environ,
            "CARGO_PROFILE_RELEASE_LTO": "thin",
            "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8",
            "NRIOS_TEST_ARCH": "5" if args.model == "esp32c6" else "1",
            "NRIOS_PROJECT_TEST_DIR": str(work),
        }
        command = ["cargo", "test", "--locked", "--release", "-p", "nrios-studio",
                   "native_studio_independent_projects", "--", "--ignored"]
        subprocess.run(["cargo", "test", "--locked", "--release", "-p", "nrios-studio", "--no-run"],
                       cwd=ROOT, env=env, check=True)
        for stage in ("build", "verify"):
            with boot(args.qemu, flash, args.model, instruction_timing=True) as port:
                subprocess.run(command, cwd=ROOT, check=True,
                               env={**env, "NRIOS_PROJECT_TEST_STAGE": stage, "NRIOS_TEST_PORT": str(port)})


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: native C/C++ project build, peer preservation, ID guard and persistence across reboot")
