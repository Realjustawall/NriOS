#!/usr/bin/env python3
"""Exercise offline Pico 2 sealing without touching a device."""

import argparse
import json
from pathlib import Path
import struct
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "ports/rp2350/boot-image.py"


def keypair(directory, name, curve="secp256k1"):
    private = directory / f"{name}.pem"
    public = directory / f"{name}-public.pem"
    subprocess.run(["openssl", "genpkey", "-algorithm", "EC",
                    "-pkeyopt", f"ec_paramgen_curve:{curve}", "-out", private], check=True)
    subprocess.run(["openssl", "pkey", "-in", private, "-pubout", "-out", public], check=True)
    return private, public


def test(picotool, source):
    command = [sys.executable, SCRIPT, "--picotool", picotool]

    def expect_failure(arguments, diagnostic):
        failed = subprocess.run([*command, *arguments], capture_output=True, text=True)
        assert failed.returncode != 0 and diagnostic in failed.stderr, (failed.stdout, failed.stderr)

    with tempfile.TemporaryDirectory(prefix="nrios-seal-") as directory:
        path = Path(directory)
        private, public = keypair(path, "boot")
        _, unrelated = keypair(path, "unrelated")
        _, wrong_curve = keypair(path, "wrong-curve", "prime256v1")
        signed = path / "sealed.uf2"
        seal = ["seal", source, signed, "--private-key", private, "--public-key", public, "--version", "2.7"]
        expect_failure([*seal, "--public-key", unrelated], "does not match")
        assert not signed.exists()

        metadata = json.loads(subprocess.check_output([*command, *seal], text=True))
        verify = ["verify", signed, "--public-key", public]
        assert metadata == json.loads(subprocess.check_output([*command, *verify], text=True))
        assert metadata["target"] == "rp2350-arm-secure" and metadata["version"] == "2.7"
        assert all(len(metadata[key]) == 64 for key in ("public_key_sha256", "uf2_sha256"))
        expect_failure([*verify, "--public-key", unrelated], "does not match")
        expect_failure([*verify, "--public-key", wrong_curve], "secp256k1")

        data = bytearray(signed.read_bytes())
        payload = path / "tampered.uf2"
        data[4 * 512 + 32 + 120] ^= 0x20
        payload.write_bytes(data)
        expect_failure(["verify", payload, "--public-key", public], "could not verify")

        trailing = path / "trailing.uf2"
        data = bytearray(signed.read_bytes())
        total, = struct.unpack_from("<I", data, 512 + 24)
        for offset in range(512, len(data), 512):
            struct.pack_into("<I", data, offset + 24, total + 1)
        extra = bytearray(data[-512:])
        destination, = struct.unpack_from("<I", extra, 12)
        struct.pack_into("<I", extra, 12, destination + 256)
        struct.pack_into("<I", extra, 20, total)
        extra[32:288] = bytes(256)
        trailing.write_bytes(data + extra)
        expect_failure(["verify", trailing, "--public-key", public], "unexpected data")
        safe_before = signed.read_bytes()
        expect_failure(seal, "output file already exists")
        assert signed.read_bytes() == safe_before
    print("RP2350 offline boot signing: trusted key, image integrity, layout, and output preservation passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--picotool", default="picotool")
    parser.add_argument("--input", type=Path, default=ROOT / "build/rp2350/nrios-pico2-mpu.bin")
    args = parser.parse_args()
    test(args.picotool, args.input)
