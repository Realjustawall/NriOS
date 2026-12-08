#!/usr/bin/env python3
"""Exercise all four Studio toolchains and check GPIO persistence in ESP32-C3 QEMU."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from types import SimpleNamespace

from qemu_lifecycle import ROOT, boot

sys.path.insert(0, str(ROOT / "tools"))
import nrios


def test(qemu, firmware, model):
    env = {
        **os.environ,
        "CARGO_PROFILE_RELEASE_LTO": "thin",
        "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8",
    }
    cargo = ["cargo", "test", "--locked", "--release", "-p", "nrios-studio"]
    subprocess.run([*cargo, "--no-run"], cwd=ROOT, env=env, check=True)
    with tempfile.TemporaryDirectory(prefix="studio-qemu-", dir=ROOT / "build") as directory:
        flash = Path(directory) / "flash.bin"
        shutil.copyfile(firmware, flash)
        with boot(qemu, flash, model, instruction_timing=True) as port:
            subprocess.run(
                [*cargo, "native_studio_toolchains_and_device", "--", "--ignored"],
                cwd=ROOT, env={**env, "NRIOS_TEST_PORT": str(port), "NRIOS_TEST_ARCH": "5" if model == "esp32c6" else "1"}, check=True,
            )
        with boot(qemu, flash, model) as port:
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                pins = nrios.transact(fd, 6, b"", endpoint.timeout)
            assert pins[:6] == bytes([2, 3, 2, 1, 0, 1]), pins
        print("PASS: Studio compiled and ran four native apps; GPIO boot configuration survived restart")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-esp-riscv32")
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    args = parser.parse_args()
    test(args.qemu, args.image, args.model)
