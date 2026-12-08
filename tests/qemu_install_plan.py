#!/usr/bin/env python3
"""Check exact merged artifacts with the read-only CLI, then boot copies in QEMU."""
import argparse
import hashlib
import shutil
import subprocess
import tempfile
from pathlib import Path

from qemu_scheduler import ROOT, boot


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="install-plan-", dir=ROOT / "build") as directory:
        work = Path(directory)
        for model, target, wrong in [("esp32c3", "1", "5"), ("esp32c6", "5", "1")]:
            clean = ROOT / "build" / f"nrios-{model}.bin"
            source = clean.read_bytes()
            digest = hashlib.sha256(source).hexdigest()

            def inspect(path, architecture=target):
                return subprocess.run([args.studio, "--plan-install", architecture, str(path)],
                                      cwd=ROOT, text=True, capture_output=True)

            result = inspect(clean)
            assert result.returncode == 0, result.stderr
            assert digest in result.stdout and "selected manually" in result.stdout, result.stdout
            assert "existing application/configuration regions" in result.stdout, result.stdout
            assert "nrios-module" in result.stdout and "No write" in result.stdout, result.stdout
            assert "nrios-data" in result.stdout, result.stdout
            assert clean.read_bytes() == source
            wrong_target = inspect(clean, wrong)
            assert wrong_target.returncode != 0 and "chip ID" in wrong_target.stderr

            corrupt = work / f"{model}-corrupt.bin"
            for offset, error in [
                (0x8094, "Partition table"),
                (0x114000, "Unexpected data"),
                (0x10000 + 24 + 8, "checksum"),
            ]:
                altered = bytearray(source)
                altered[offset] ^= 0x80
                corrupt.write_bytes(altered)
                result = inspect(corrupt)
                assert result.returncode != 0 and error in result.stderr, result.stderr
            corrupt.write_bytes(source[:-1])
            assert "exactly 4 MiB" in inspect(corrupt).stderr

            emulated = work / f"{model}-boot.bin"
            shutil.copyfile(clean, emulated)
            with boot(args.qemu, emulated, model):
                pass
            assert clean.read_bytes() == source
            print(f"PASS {model}: read-only preview, mutations rejected; copied image booted")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--studio", type=Path, default=ROOT / "target/release/nrios-studio")
    exercise(parser.parse_args())
