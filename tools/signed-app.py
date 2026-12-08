#!/usr/bin/env python3
"""Create an NRS2 Ed25519 envelope or extract the raw public key."""

import argparse
from pathlib import Path
import subprocess
import tempfile

ED25519_SPKI = bytes.fromhex("302a300506032b6570032100")
MAX_PACKAGE = 48 + 2048


def public_key(path):
    der = subprocess.check_output(["openssl", "pkey", "-pubin", "-in", str(path), "-outform", "DER"])
    if not der.startswith(ED25519_SPKI) or len(der) != len(ED25519_SPKI) + 32:
        raise ValueError("the PEM must contain an Ed25519 public key")
    return der[-32:]


def envelope(package, private_key):
    with package.open("rb") as source:
        payload = source.read(MAX_PACKAGE + 1)
    if not payload.startswith(b"NRA1") or not 52 <= len(payload) <= MAX_PACKAGE:
        raise ValueError("expected an unsigned NriOS application")
    # OpenSSL requires a seekable input for one-shot Ed25519 signing.
    # Sign the validated bytes even if the build path changes concurrently.
    with tempfile.TemporaryDirectory(prefix="nrios-sign-") as directory:
        stable_input = Path(directory) / "package.nra"
        stable_input.write_bytes(payload)
        signature = subprocess.check_output(
            ["openssl", "pkeyutl", "-sign", "-rawin", "-inkey", str(private_key), "-in", str(stable_input)]
        )
    if len(signature) != 64:
        raise ValueError("the signing key must be Ed25519")
    return b"NRS2" + signature + payload


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    public = commands.add_parser("public-key")
    public.add_argument("key", type=Path)
    sign = commands.add_parser("sign")
    sign.add_argument("package", type=Path)
    sign.add_argument("key", type=Path)
    sign.add_argument("output", type=Path)
    args = parser.parse_args()
    if args.command == "public-key":
        print(public_key(args.key).hex())
    else:
        data = envelope(args.package, args.key)
        with args.output.open("xb") as file:
            file.write(data)
