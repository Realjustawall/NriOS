#!/usr/bin/env python3
"""Seal or verify a Pico 2 boot image offline with picotool."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import struct
import subprocess
import sys
import tempfile

import uf2

START = uf2.START
JOURNAL = START + uf2.FIRMWARE_LIMIT
UF2_BLOCK = 512
HEADER = struct.Struct("<8I")
ECDSA_SECP256K1_SPKI = bytes.fromhex("3056301006072a8648ce3d020106052b8104000a03420004")


def run(argv):
    result = subprocess.run(
        argv, stdin=subprocess.DEVNULL, capture_output=True, timeout=30, check=False,
        env={**os.environ, "LC_ALL": "C"},
    )
    if result.returncode:
        # Keep key paths and subprocess diagnostics out of build output.
        raise ValueError(f"{Path(argv[0]).name} {argv[1]} exited with status {result.returncode}")
    return result.stdout


def public_key(path, *, public=True):
    form = ["-pubin"] if public else []
    der = run(["openssl", "ec", *form, "-in", str(path),
               "-pubout", "-conv_form", "uncompressed", "-outform", "DER"])
    if not der.startswith(ECDSA_SECP256K1_SPKI) or len(der) != len(ECDSA_SECP256K1_SPKI) + 64:
        raise ValueError("the boot key must be a secp256k1 EC key")
    return der[len(ECDSA_SECP256K1_SPKI):]


def decode_uf2(data):
    if not 2 * UF2_BLOCK <= len(data) <= (1 + (JOURNAL - START) // 256) * UF2_BLOCK:
        raise ValueError("invalid UF2 size or size exceeds the reserved flash boundary")
    if len(data) % UF2_BLOCK:
        raise ValueError("truncated UF2 block")

    blocks = len(data) // UF2_BLOCK - 1
    image = bytearray()
    for index in range(blocks + 1):
        block = data[index * UF2_BLOCK:(index + 1) * UF2_BLOCK]
        magic1, magic2, flags, address, size, number, count, family = HEADER.unpack_from(block)
        if (magic1, magic2, struct.unpack_from("<I", block, 508)[0]) != (
            0x0A324655, 0x9E5D5157, 0x0AB16F30,
        ) or size != 256:
            raise ValueError("invalid UF2 block header")
        if index == 0:
            # RP2350-E10 requires one ignored absolute block before the image.
            if (flags, address, number, count, family) != (0xA000, 0x10FFFF00, 0, 2, 0xE48BFF57):
                raise ValueError("missing RP2350-E10 ignored absolute block")
            if (block[32:288] != b"\xef" * 256
                    or struct.unpack_from("<I", block, 288)[0] != 0x9957E304
                    or any(block[292:508])):
                raise ValueError("invalid RP2350-E10 ignored block payload")
            continue
        if (flags, address, number, count, family) != (
            0x2000, START + (index - 1) * 256, index - 1, blocks, 0xE48BFF59,
        ):
            raise ValueError("expected contiguous RP2350 ARM Secure image pages")
        image.extend(block[32:288])
    return image


def parse_metadata(text):
    blocks = []
    for line in text.splitlines():
        if re.fullmatch(r"Metadata Block \d+", line.strip()):
            blocks.append({})
            continue
        if blocks:
            name, sep, value = line.partition(":")
            if sep:
                name = name.strip()
                if name in blocks[-1]:
                    raise ValueError("duplicate picotool metadata field")
                blocks[-1][name] = value.strip()
    if len(blocks) != 2 or any(
        item.get("target chip") != "RP2350" or item.get("image type") != "ARM Secure"
        or item.get("block type") != "image def"
        for item in blocks
    ):
        raise ValueError("expected the two-block RP2350 ARM Secure metadata loop")
    return blocks


def verify(picotool, path, key, *, sealed_bytes=None):
    # Bound reads before invoking the external parser on the same bytes.
    max_file = (1 + (JOURNAL - START) // 256) * UF2_BLOCK
    with path.open("rb") as file:
        data = file.read(max_file + 1)
    image = decode_uf2(data)
    if sealed_bytes is not None and (
        not image.startswith(sealed_bytes)
        or any(byte not in (0, 0xff) for byte in image[len(sealed_bytes):])
    ):
        raise ValueError("UF2 conversion changed the sealed binary payload")
    stack, reset = struct.unpack_from("<II", image)
    if stack <= 0x20000000 or stack > 0x20082000 or stack % 8 or reset % 2 == 0:
        raise ValueError("invalid Pico 2 vectors")

    with tempfile.TemporaryDirectory(prefix="nrios-boot-check-") as directory:
        snapshot = Path(directory) / "image.uf2"
        snapshot.write_bytes(data)
        first, signed = parse_metadata(
            run([picotool, "info", "--metadata", str(snapshot)]).decode("utf-8")
        )
    if any(field in first for field in ("hash", "signature", "public key")):
        raise ValueError("unexpected authentication metadata in the first block")
    if signed.get("extra security") != "enabled":
        raise ValueError("the signed image is missing the ARM extra-security flag")
    if signed.get("hash") != "verified" or signed.get("signature") != "verified":
        raise ValueError("picotool could not verify the boot hash and signature")
    if signed.get("public key", "").lower() != key.hex():
        raise ValueError("embedded boot key does not match the trusted public key")

    first_at, signed_at = (int(block["address"], 16) for block in (first, signed))
    if first.get("next block address") != f"0x{signed_at:08x}" or signed.get("next block address") != f"0x{first_at:08x}":
        raise ValueError("invalid RP2350 metadata block links")
    if not START <= first_at < START + 4096 or not first_at < signed_at < START + len(image):
        raise ValueError("metadata addresses are outside the image")
    if not START <= (reset & ~1) < signed_at:
        raise ValueError("reset vector is outside the authenticated image")
    if signed.get("vector table") != f"0x{START:08x}" or signed.get("entry point") != f"EP 0x{reset:08x}, SP 0x{stack:08x}":
        raise ValueError("authenticated entry point and vector table do not match the board image")
    load_map = [value for name, value in signed.items() if name.startswith("load map entry ")]
    if load_map != [f"Load 0x{START:08x}->0x{signed_at:08x}"]:
        raise ValueError("authentication does not cover the complete firmware payload")
    trailer = struct.pack("<iI", first_at - signed_at, 0xAB123579)
    end = image.find(trailer, signed_at - START)
    signed_end = end + len(trailer)
    if (end == -1 or end % 4 or len(image) != (signed_end + 255) // 256 * 256
            or any(byte not in (0, 0xff) for byte in image[signed_end:])):
        raise ValueError("unexpected data after the signed metadata")
    version = signed.get("version", "")
    if not re.fullmatch(r"[0-9]+\.[0-9]+", version) or "rollback rows" in signed:
        raise ValueError("expected versioned boot metadata without OTP rollback rows")
    return {
        "target": "rp2350-arm-secure",
        "version": version,
        "public_key_sha256": hashlib.sha256(key).hexdigest(),
        "uf2_sha256": hashlib.sha256(data).hexdigest(),
    }


def seal(args, expected):
    if public_key(args.private_key, public=False) != expected:
        raise ValueError("boot private key does not match the trusted public key")
    major, minor = (int(part) for part in args.version.split("."))
    if not 0 <= major <= 65535 or not 0 <= minor <= 65535 or not (major or minor):
        raise ValueError("boot version requires two unsigned 16-bit components")
    with args.input.open("rb") as file:
        payload = file.read(JOURNAL - START + 1)
    # Check stock NriOS Boot ROM metadata and the board flash bound.
    next(uf2.encode(payload))

    with tempfile.TemporaryDirectory(prefix=".nrios-boot-", dir=args.output.parent) as directory:
        path = Path(directory)
        original, sealed, image = (path / filename for filename in ("source.bin", "sealed.bin", "image.uf2"))
        original.write_bytes(payload)
        run([args.picotool, "seal", "--hash", "--sign", str(original), str(sealed),
             str(args.private_key.resolve()), "--major", str(major), "--minor", str(minor)])
        with sealed.open("rb") as file:
            sealed_bytes = file.read(JOURNAL - START + 1)
        if not len(payload) < len(sealed_bytes) <= JOURNAL - START:
            raise ValueError("signed binary does not fit below the flash journals")
        # Picotool links the unsigned image definition to the appended signed
        # block. That link is the only expected change to the original bytes.
        image_def = struct.pack("<5I", *uf2.IMAGE_DEF)
        first = payload.index(image_def, 0, 4096)
        link = first + 12
        next_block, = struct.unpack_from("<i", sealed_bytes, link)
        if (not len(payload) <= first + next_block < len(sealed_bytes)
                or sealed_bytes[:link] != payload[:link]
                or sealed_bytes[link + 4:len(payload)] != payload[link + 4:]):
            raise ValueError("sealing changed original bytes outside the image metadata link")
        run([args.picotool, "uf2", "convert", str(sealed), str(image),
             "--family", "0xe48bff59", "--abs-block"])
        report = verify(args.picotool, image, expected, sealed_bytes=sealed_bytes)
        if report["version"] != f"{major}.{minor}":
            raise ValueError("signed image version does not match the requested version")
        try:
            os.link(image, args.output)
        except FileExistsError:
            raise ValueError("the output file already exists") from None
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--picotool", default="picotool")
    subcommands = parser.add_subparsers(dest="command", required=True)
    signing = subcommands.add_parser("seal")
    signing.add_argument("input", type=Path, help="NriOS Pico 2 flat .bin image")
    signing.add_argument("output", type=Path, help="new signed .uf2 image")
    signing.add_argument("--private-key", type=Path, required=True)
    signing.add_argument("--public-key", type=Path, required=True)
    signing.add_argument("--version", required=True, metavar="MAJOR.MINOR")
    checking = subcommands.add_parser("verify")
    checking.add_argument("input", type=Path)
    checking.add_argument("--public-key", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.command == "seal" and not re.fullmatch(r"[0-9]{1,5}\.[0-9]{1,5}", args.version):
            raise ValueError("boot version must use MAJOR.MINOR")
        key = public_key(args.public_key)
        report = seal(args, key) if args.command == "seal" else verify(args.picotool, args.input, key)
    except (OSError, ValueError, KeyError, subprocess.TimeoutExpired) as error:
        print(f"nrios boot image: {error}", file=sys.stderr)
        return 1
    print(json.dumps(report, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
