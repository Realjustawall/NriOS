#!/usr/bin/env python3
"""Verify signed ESP32-C3 or ESP32-C6 deployment with ephemeral Ed25519 keys."""

from argparse import ArgumentParser
import os
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
from types import SimpleNamespace

from qemu_lifecycle import ROOT, boot, check_analog_modules, check_ecm, check_i2c_modules, check_spi_module, cli

sys.path.insert(0, str(ROOT / "tools"))
import nrios


def command(*args, **kwargs):
    subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def denied(request, op, payload, expected):
    try:
        request(op, payload)
    except ValueError as error:
        assert expected in str(error), error
    else:
        raise AssertionError(f"unapproved request {op} succeeded")


def test(qemu, directory, image, key, model, *, stack_probe=None):
    flash = directory / "flash.bin"
    shutil.copyfile(image, flash)
    packages = ROOT / ("build/apps-c6" if model == "esp32c6" else "build/apps")
    artifacts = []
    for package in ("counter", "counter-v2"):
        output = directory / f"{package}.nrs"
        command(sys.executable, "tools/signed-app.py", "sign", packages / f"{package}.nra", key, output)
        artifacts.append(output.read_bytes())
    original, release = artifacts
    conflicting_body = bytearray((packages / "counter.nra").read_bytes())
    struct.pack_into("<I", conflicting_body, 12, 2)
    conflicting_body[44:48] = nrios.crc(conflicting_body[:44])
    conflicting_package = directory / "conflicting.nra"
    conflicting_signature = directory / "conflicting.nrs"
    conflicting_package.write_bytes(conflicting_body)
    command(sys.executable, "tools/signed-app.py", "sign", conflicting_package, key, conflicting_signature)
    id_bytes = struct.pack("<I", 1)
    with boot(qemu, flash, model, stack_probe=stack_probe) as port:
        security = cli(port, "security")
        assert security["signed_application_policy"] is True
        # Exercise the actual CLI before the direct protocol probes below.
        # The host must pass the envelope through, but never authenticate it.
        broken_path = directory / "bad-signature.nrs"
        broken_path.write_bytes(original[:4] + bytes([original[4] ^ 1]) + original[5:])
        for file in (packages / "counter.nra", broken_path):
            failure = cli(port, "install", file, check=False)
            assert failure.returncode != 0 and "signed deployment" in failure.stderr, failure.stderr
        assert cli(port, "list") == []
        assert cli(port, "install", directory / "counter.nrs")["id"] == 1
        endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
        with nrios.connection(endpoint) as fd:
            def request(op, payload=b""):
                return nrios.transact(fd, op, payload, endpoint.timeout)

            assert request(12)[0] == 1
            check_ecm(request, model)
            denied(request, 3, (packages / "counter.nra").read_bytes(), "signed deployment")
            broken = release[:4] + bytes([release[4] ^ 1]) + release[5:]
            denied(request, 3, broken, "signed deployment")
            assert request(3, original) == request(3, original)
            assert request(5, id_bytes) == struct.pack("<iBI", 102, 1, 101)
            updated = request(3, release)
            assert request(3, release) == updated
            denied(request, 3, original, "rollback")
            denied(request, 3, conflicting_signature.read_bytes(), "rollback")
            denied(request, 4, id_bytes, "signed deployment")
            denied(request, 35, id_bytes + bytes(2), "signed deployment")
            denied(request, 36, b"", "signed deployment")
            denied(request, 37, id_bytes + bytes([1]), "signed deployment")
            denied(request, 38, b"", "signed deployment")
            denied(request, 41, b"", "signed deployment")
            denied(request, 42, bytes([3, 0x77, 0x3d]), "signed deployment")
            denied(request, 43, b"", "signed deployment")
            denied(request, 44, bytes([1, 0]) + b"A", "signed deployment")
            denied(request, 45, b"", "signed deployment")
            denied(request, 46, bytes(13), "signed deployment")
            denied(request, 47, b"", "signed deployment")
            denied(request, 47, struct.pack("<I", 1), "signed deployment")
            denied(request, 47, bytes(12) + b"New", "signed deployment")
            denied(request, 48, b"", "signed deployment")
            denied(request, 53, b"", "signed deployment")
            denied(request, 53, bytes([1, 0x49]), "signed deployment")
            denied(request, 54, b"", "signed deployment")
            denied(request, 55, b"", "signed deployment")
            denied(request, 7, b"\x03\x02\x01\x00", "signed deployment")
            denied(request, 8, b"\x03\x01", "signed deployment")
            check_i2c_modules(request, model, signed=True)
            check_spi_module(request, model, signed=True)
            check_analog_modules(request, model, signed=True)
    with boot(qemu, flash, model, stack_probe=stack_probe) as port:
        endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
        with nrios.connection(endpoint) as fd:
            assert nrios.transact(fd, 2, b"", endpoint.timeout) == b"\1" + updated
            assert nrios.transact(fd, 5, id_bytes, endpoint.timeout) == struct.pack("<iBI", 302, 1, 301)
            assert nrios.transact(fd, 39, b"", endpoint.timeout)[0] == 0
            assert nrios.transact(fd, 40, b"", endpoint.timeout) == bytes([0, 4, 0])
            if stack_probe is None:
                from qemu_pin_leases import fixture as pin_fixture
                pin_fixture(directory, 1 if model == "esp32c3" else 5, "PIN_UNAVAILABLE", 52)
                signed_probe = directory / "pin-unavailable.nrs"
                command(sys.executable, "tools/signed-app.py", "sign", directory / "PIN_UNAVAILABLE.nra", key, signed_probe)
                nrios.transact(fd, 3, signed_probe.read_bytes(), endpoint.timeout)
                probe = nrios.transact(fd, 5, struct.pack("<I", 52), endpoint.timeout)
                assert struct.unpack_from("<iBI", probe)[1:] == (1, 5303)
    print("Signed deployment: valid signatures, authenticity checks, rollback denial, and reboot passed")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-esp-riscv32")
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path)
    parser.add_argument("--key", type=Path)
    args = parser.parse_args()
    if (args.image is None) != (args.key is None):
        parser.error("--image and --key must be supplied together")
    with tempfile.TemporaryDirectory(prefix="security-", dir=ROOT / "build") as directory:
        directory = Path(directory)
        if args.image is None:
            key = directory / "test-private.pem"
            public = directory / "test-public.pem"
            image = directory / "protected.bin"
            command("openssl", "genpkey", "-algorithm", "ED25519", "-out", key)
            command("openssl", "pkey", "-in", key, "-pubout", "-out", public)
            command("tools/build-protected.sh", public, args.model, env={**os.environ, "NRIOS_PROTECTED_IMAGE": str(image)})
        else:
            image, key = args.image.resolve(), args.key.resolve()
        test(args.qemu, directory, image, key, args.model)
