#!/usr/bin/env python3
"""Exercise persistent TMP102 settings against real ESP32-C3/C6 QEMU firmware."""
from argparse import ArgumentParser
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import tempfile
import time
from types import SimpleNamespace
from unittest import TestCase

from qemu_bus_leases import fixture
from qemu_lifecycle import ROOT, boot, cli, nrios

BASE = 0x11d000
END = BASE + 4096
TABLE = 0x8000


def partition_variant(image, kind):
    changed = bytearray(image)
    at = TABLE
    while changed[at:at+2] == b"\xaa\x50":
        if changed[at+12:at+24] == b"nrios-tmp102":
            break
        at += 32
    else:
        raise AssertionError("missing TMP102 partition in test input")
    assert changed[at+32:at+34] == b"\xeb\xeb"
    if kind == "missing":
        changed[at:at+32] = changed[at+32:at+64]
        changed[at+32:at+64] = b"\xff" * 32
        digest = at + 16
        end = at
    else:
        if kind == "encrypted_flag":
            struct.pack_into("<I", changed, at + 28, 1)
        elif kind == "wrong_subtype":
            changed[at + 3] = 7
        else:
            raise AssertionError(kind)
        end = at + 32
        digest = end + 16
    changed[digest:digest+16] = hashlib.md5(changed[TABLE:end]).digest()
    return changed


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="tmp102-profiles-", dir=ROOT / "build") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        image = args.image.read_bytes()
        assert image[BASE:END] == b"\xff" * 4096
        flash.write_bytes(image)
        with boot(args.qemu, flash, args.model) as port:
            assert cli(port, "tmp102-profile") == {
                "enabled": True, "address": "0x48", "generation": 0, "changes_remaining": 256}
            assert cli(port, "tmp102-save", "0x49", "--disable") == {
                "enabled": False, "address": "0x49", "generation": 1, "changes_remaining": 255}
            assert cli(port, "tmp102-save", "0x49", "--disable")["changes_remaining"] == 255
            cli(port, "module-set", "--bme280", "0x77", "--ssd1306", "0x3d", "--disable-bme280")
        with boot(args.qemu, flash, args.model) as port:
            disabled = cli(port, "tmp102-profile")
            assert (disabled["enabled"], disabled["address"], disabled["generation"]) == (False, "0x49", 1)
            assert cli(port, "module-settings")["bme280"] == {"enabled": False, "address": "0x77"}
            assert cli(port, "module-settings")["ssd1306"] == {"enabled": True, "address": "0x3d"}
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                def request(op, body=b""):
                    return nrios.transact(fd, op, body, 3.0)

                def deny(op, payload, expected):
                    with TestCase().assertRaises(nrios.DeviceStatus) as failure:
                        request(op, payload)
                    assert failure.exception.status in expected, failure.exception.status

                deny(54, b"", [30])
                deny(53, bytes([2, 0x49]), [3])
                assert request(53, bytes([1, 0x49])) == struct.pack("<BBHH", 1, 0x49, 2, 254)
                deny(54, b"", [16, 17])  # QEMU does not attach a physical sensor.
                arch = 1 if args.model == "esp32c3" else 5
                request(3, fixture(work, arch, "BUS_HOLD", 61, sensor=0x49))
                ident = struct.pack("<I", 61)
                request(10, ident)
                deadline = time.monotonic() + 2
                while request(40)[2] != 2:
                    assert time.monotonic() < deadline
                request(31, ident)
                deny(54, b"", [29])
                deny(53, bytes([0, 0x49]), [29])
                request(11, ident)
                deny(54, b"", [16, 17])
        flash_bytes = flash.read_bytes()
        assert flash_bytes[BASE:BASE+4] == b"NRT1"
        assert flash_bytes[BASE+16:BASE+20] == b"NRT1"
        assert flash_bytes[BASE+32:END] == b"\xff" * (4096 - 32)

        corrupt = bytearray(image)
        corrupt[BASE:BASE+7] = b"foreign"
        for variant in [corrupt] + [partition_variant(image, kind) for kind in
                                    ("missing", "encrypted_flag", "wrong_subtype")]:
            flash.write_bytes(variant)
            with boot(args.qemu, flash, args.model) as port:
                endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
                with nrios.connection(endpoint) as fd:
                    for op, payload in [(53, b""), (53, bytes([1, 0x49])), (54, b"")]:
                        with TestCase().assertRaises(nrios.DeviceStatus) as failure:
                            nrios.transact(fd, op, payload, 3.0)
                        assert failure.exception.status == 6
            assert flash.read_bytes()[BASE:END] == variant[BASE:END]
        if args.studio_client:
            flash.write_bytes(image)
            for phase in ("save", "reopen"):
                with boot(args.qemu, flash, args.model) as port:
                    subprocess.run(
                        ["cargo", "test", "--locked", "-p", "nrios-studio",
                         "tmp102_studio_client_qemu", "--", "--ignored"],
                        cwd=ROOT, check=True, env={**os.environ, "NRIOS_TEST_PORT": str(port),
                                                    "NRIOS_TMP102_TEST_PHASE": phase},
                    )
    print(f"PASS {args.model}: TMP102 preferences persist, respect leases, and fail closed")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=("esp32c3", "esp32c6"), required=True)
    parser.add_argument("--qemu", required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--studio-client", action="store_true")
    exercise(parser.parse_args())
