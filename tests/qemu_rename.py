#!/usr/bin/env python3
"""Verify transactional native app relabeling using real development firmware."""
import argparse
import json
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile

from qemu_autostart import session
from qemu_scheduler import ROOT, boot, nrios, parse
from riscv_kernel_features import fixture


def denied(action, status):
    try:
        action()
    except nrios.DeviceStatus as error:
        assert error.status == status, error.status
    else:
        raise AssertionError(f"expected denial {status}")


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="native-rename-") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        first = struct.pack("<I", 1)
        second = struct.pack("<I", 2)
        arch = {"esp32c3": 1, "esp32c6": 5}[args.model]
        a = (args.apps / "counter.nra").read_bytes()
        b = fixture(work, arch, "spin", 2)
        with session(args, flash) as request:
            assert request(47) == bytes([16])
            request(3, a)
            request(3, b)
            token = request(47, first)
            assert len(token) == 42
            assert nrios.metadata(token[12:])["name"] == "Counter"
            request(37, first + b"\1")
            request(46, token[:12] + bytes([2]))
            assert request(47, token[:12] + b"Counter") == token[12:]
            assert request(47, first) == token, "no-op rename should not rotate its token"
            denied(lambda: request(47, token[:12] + b" " * 16), 3)
            denied(lambda: request(47, token[:12] + b"x" * 17), 3)
            denied(lambda: request(47, token[:12] + b"\0"), 3)
            peer = request(47, second)
            request(10, second)
            denied(lambda: request(47, peer[:12] + b"Hold"), 12)

            updated = nrios.metadata(request(47, token[:12] + b"Renamed"))
            assert updated == {**nrios.metadata(token[12:]), "name": "Renamed"}
            denied(lambda: request(47, token[:12] + b"Stale"), 31)
            assert request(36) == b"\0\0" and request(45) == b"\0\0"
            assert parse(request(9))[1][2][0] == 1
            renamed_bytes = nrios.receive_package(request, 1)
            assert renamed_bytes[:24] == a[:24] and renamed_bytes[48:] == a[48:]
            assert nrios.receive_package(request, 2) == b
            assert struct.unpack_from("<i", request(5, first))[0] == 102
            request(11, second)

        with session(args, flash) as request:
            assert request(36) == b"\0\0"
            assert nrios.receive_package(request, 1) == renamed_bytes
            assert nrios.receive_package(request, 2) == b

        with boot(args.qemu, flash, args.model) as port:
            common = [sys.executable, ROOT / "tools/nrios.py"]
            opts = ["--emulator-port", str(port)]
            cap = json.loads(subprocess.check_output([*common, "rename-caps", *opts]))
            assert cap == {"max_name_bytes": 16}
            out = json.loads(subprocess.check_output([*common, "rename", *opts, "1", "CLI label"]))
            assert out["name"] == "CLI label" and out["version"] == 1


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--apps", type=Path, default=ROOT / "build/apps")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args)
    print(f"PASS {args.model}: rename, exact stale refusal, active peer, boot policy invalidation and CLI")
