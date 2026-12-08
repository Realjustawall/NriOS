#!/usr/bin/env python3
"""Exercise the actual Studio build button, clickable diagnostics, and install guard."""
from argparse import ArgumentParser
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

from qemu_lifecycle import ROOT, boot


def exercise(args):
    build = ROOT / "build"
    build.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="studio-build-locations-", dir=build) as temp:
        flash = Path(temp) / "flash.bin"
        shutil.copyfile(args.image, flash)
        with boot(args.qemu, flash, args.model) as port:
            subprocess.run(
                ["cargo", "test", "--locked", "-p", "nrios-studio",
                 "build_locations_studio_clang_and_no_bad_deploy", "--", "--ignored"],
                cwd=ROOT, env={**os.environ, "NRIOS_TEST_PORT": str(port)}, check=True,
            )


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=["esp32c3", "esp32c6"], required=True)
    parser.add_argument("--qemu", required=True)
    parser.add_argument("--image", type=Path, required=True)
    exercise(parser.parse_args())
