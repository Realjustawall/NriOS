#!/usr/bin/env python3
"""Verify signed Pico packages and the combined profile with ephemeral keys."""

from argparse import ArgumentParser
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest

from rp2040_lifecycle import boot
from stm32_lifecycle import ROOT, check_run, native_package, nrios, package

BUILD = ROOT / "build/rp2040"


def command(*args, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def prep(args, directory):
    key, other_key, public = (directory / name for name in ("signing.pem", "other.pem", "public.pem"))
    for private in (key, other_key):
        command("openssl", "genpkey", "-algorithm", "ED25519", "-out", private)
    command("openssl", "pkey", "-in", key, "-pubout", "-out", public)
    public_hex = command(sys.executable, "tools/signed-app.py", "public-key", public,
                         capture_output=True, text=True).stdout.strip()

    target_dir = directory / "target"
    env = dict(os.environ, CARGO_TARGET_DIR=str(target_dir), NRIOS_ED25519_PUBKEY_HEX=public_hex,
               NRIOS_SIGNED_OUTPUT_DIR=str(directory))
    command("ports/rp2040/build-signed.sh", public, env=env)
    env["CARGO_TARGET_DIR"] = str(target_dir / public_hex)
    elf = Path(env["CARGO_TARGET_DIR"]) / "thumbv6m-none-eabi/release/nrios-rp2040"
    assert (directory / "nrios-pico-signed.uf2").stat().st_size > 512
    print(f"Signed Pico board binary: {(directory / 'nrios-signed-board.bin').stat().st_size} bytes", flush=True)
    for extra, output in [("", "signed-sim.bin"), (",protected-mpu", "signed-mpu-sim.bin")]:
        command("cargo", "build", "--locked", "--release", "--target", "thumbv6m-none-eabi",
                "-p", "nrios-rp2040", "--features", f"qemu-volatile,signed-apps{extra}", env=env)
        command("llvm-objcopy", "-O", "binary", elf, directory / output)

    def signed(label, body, signer=key):
        unsigned = directory / f"{label}.nra"
        output = directory / f"{label}.nrs"
        unsigned.write_bytes(body)
        command(sys.executable, "tools/signed-app.py", "sign", unsigned, signer, output)
        return output.read_bytes()

    target = dict(arch=6, cpu="cortex-m0plus", port="rp2040")
    unsigned = package(directory, 1, 1, 101, **target)
    update = package(directory, 1, 2, 202, **target)
    conflict = package(directory, 1, 2, 303, **target)
    # Pad the native code through the full decoder and store payload limit.
    maximal = native_package(b"\x2a\x20\x70\x47" + b"\x00\xbf" * 1022, 6, 2, 1)
    return unsigned, signed("original", unsigned), signed("release", update), signed("conflict", conflict), signed("foreign", update, other_key), signed("maximum", maximal)


def verify(args, directory, artifacts):
    unsigned, original, release, conflict, foreign, maximal = artifacts
    id1, id2 = struct.pack("<I", 1), struct.pack("<I", 2)
    assert_error = unittest.TestCase().assertRaisesRegex
    for image, mpu_required in [("signed-sim.bin", False), ("signed-mpu-sim.bin", True)]:
        endpoint_args = SimpleNamespace(node=args.node, emulator=args.emulator, bootrom=args.bootrom,
                                        image=directory / image)
        with boot(endpoint_args) as endpoint, nrios.connection(endpoint) as fd:
            def request(op, body=b""):
                return nrios.transact(fd, op, body, 15.0)

            assert request(12) == b"\1\0"
            assert request(13) == bytes([4, 5, 16, 16, 0])
            with assert_error(ValueError, "signed deployment"):
                request(14, bytes([0x50, 1, 0, 0x10]))
            assert request(13)[-1] == 0
            assert struct.unpack("<5BI", request(21))[:5] == (10, 11, 8, 9, 32)
            with assert_error(ValueError, "signed deployment"):
                request(22, bytes([0, 0x10]))
            assert request(23) == bytes([0x76, 0x77])
            with assert_error(ValueError, "signed deployment"):
                request(24, bytes([0x76]))
            assert request(25) == bytes([0x3c, 0x3d, 128, 64, 16])
            with assert_error(ValueError, "signed deployment"):
                request(26, bytes([0x3c, 1, 0]) + b"A")
            damaged_signature = original[:4] + bytes([original[4] ^ 1]) + original[5:]
            changed_body = release[:68] + conflict[68:]
            for damaged in (unsigned, foreign, damaged_signature, changed_body):
                with assert_error(ValueError, "signed deployment"):
                    request(3, damaged)
            first = request(3, original)
            assert request(2) == b"\1" + first
            if mpu_required:
                for op in (5, 10):
                    with assert_error(ValueError, "required memory isolation"):
                        request(op, id1)
                continue
            check_run(request, 1, 101)
            updated = request(3, release)
            assert request(3, release) == updated
            for old in (original, conflict):
                with assert_error(ValueError, "rollback"):
                    request(3, old)
            assert request(2) == b"\1" + updated
            check_run(request, 1, 202)
            request(3, maximal)
            assert struct.unpack("<iB", request(5, id2)) == (42, 0)
            for op, payload in [(4, id1), (7, b"\x0f\x02\x01\x00"), (8, b"\x0f\x01"), (16, b"\x80")]:
                with assert_error(ValueError, "signed deployment"):
                    request(op, payload)
            assert request(6) == bytes([2, 15, 0, 0, 0, 0, 25, 0, 0, 0, 0])
    print("RP2040: signatures, rollback rejection, maximum package, mutation restrictions, and fail-closed MPU passed")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--node", default="node")
    parser.add_argument("--emulator", required=True, help="rp2040js ESM entry path")
    parser.add_argument("--bootrom", required=True, help="RP2040 B1 Boot ROM TypeScript file")
    arguments = parser.parse_args()
    BUILD.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="security-", dir=BUILD) as scratch:
        path = Path(scratch)
        verify(arguments, path, prep(arguments, path))
