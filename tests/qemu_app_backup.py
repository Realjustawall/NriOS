#!/usr/bin/env python3
"""Exercise Studio's CLI backup and non-mutating restore-plan entry points."""
import argparse
from pathlib import Path
import shutil
import struct
import subprocess
import tempfile

from qemu_scheduler import ROOT, boot, nrios


def command(args, *argv, fail_on=None):
    result = subprocess.run([args.studio, *map(str, argv)], capture_output=True, text=True, cwd=ROOT)
    if fail_on is not None:
        assert result.returncode != 0 and fail_on in result.stderr, result.stderr
    else:
        assert result.returncode == 0, result.stderr
    return result.stdout


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="app-backup-", dir=ROOT / "build") as directory:
        root = Path(directory)
        flash = root / "flash.bin"
        shutil.copyfile(args.image, flash)
        backup = root / "native.nrbk"
        with boot(args.qemu, flash, args.model) as port:
            endpoint = f"qemu:{port}"
            if args.signed:
                command(args, "--backup-apps", endpoint, backup, fail_on="development device")
                assert not backup.exists()
                return
            uri = argparse.Namespace(port=None, emulator_port=port, timeout=5.0)
            a = (args.apps / "counter.nra").read_bytes()
            b = (args.apps / "signal.nra").read_bytes()
            before = root / "none.nrbk"
            command(args, "--backup-apps", endpoint, before, fail_on="No installed")
            assert not before.exists()
            with nrios.connection(uri) as stream:
                nrios.transact(stream, 3, a, 5, sequence=20)
                nrios.transact(stream, 3, b, 5, sequence=21)
            command(args, "--backup-apps", endpoint, backup)
            baseline = backup.read_bytes()
            assert "SHA-256" in command(args, "--inspect-backup", backup)
            command(args, "--backup-apps", endpoint, backup, fail_on="Cannot create")
            assert backup.read_bytes() == baseline
            extracted = root / "extracted"
            command(args, "--extract-backup", backup, extracted)
            assert (extracted / "app-1-v1.nra").read_bytes() == a
            assert (extracted / "app-2-v1.nra").read_bytes() == b
            command(args, "--extract-backup", backup, extracted, fail_on="new directory")
            corrupt = root / "corrupt.nrbk"
            corrupt.write_bytes(baseline[:-1] + bytes([baseline[-1] ^ 1]))
            command(args, "--extract-backup", corrupt, root / "unwritten", fail_on="checksum")
            assert not (root / "unwritten").exists()
            occupied = command(args, "--plan-restore", backup, endpoint)
            assert occupied.count("ID occupied") == 2, occupied
            with nrios.connection(uri) as stream:
                nrios.transact(stream, 4, struct.pack("<I", 1), 5, sequence=22)
            after = command(args, "--plan-restore", backup, endpoint)
            assert after.count("fits a currently free slot") == 1 and after.count("ID occupied") == 1, after
            with nrios.connection(uri) as stream:
                assert nrios.transact(stream, 2, b"", 5, sequence=23)[0] == 1
                assert nrios.receive_package(lambda op, data: nrios.transact(stream, op, data, 5), 2) == b


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--apps", type=Path, default=ROOT / "build/apps")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--studio", type=Path, default=ROOT / "target/release/nrios-studio")
    parser.add_argument("--signed", action="store_true")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: " + ("signed backup denied" if args.signed else "exact backup, safe extraction, restore planning and peer preservation"))
