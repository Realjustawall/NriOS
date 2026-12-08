#!/usr/bin/env python3
"""Build a plaintext 4 MiB ESP32 or ESP32-S3 ROM boot image for QEMU."""

from argparse import ArgumentParser
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory

PORT = Path(__file__).resolve().parent
SIZE = 4 * 1024 * 1024
MARKER_ADDRESS = 0x300000
RESERVED_SIZE = 0x5000
MARKER = b"NRIOS-S3-JOURNAL"
SIGNED_MARKER = b"NRIOS-S3-SIGNED!"
LX6_MARKER = b"NRIOS-LX-JOURNAL"
LX6_SIGNED_MARKER = b"NRIOS-LX-SIGNED!"
PARTITIONS = {"esp32": "partitions-lx6.csv", "esp32s3": "partitions-s3.csv"}


def build_image(chip, public_key, lx6_journal):
    with TemporaryDirectory(prefix=f"nrios-{chip}-flash-") as scratch:
        directory = Path(scratch)
        command = [PORT / "build.sh", chip]
        if public_key is not None:
            command.extend(["--signed", public_key.resolve(strict=True)])
        environment = dict(os.environ, NRIOS_XTENSA_FLASH_OUTPUT_DIR=scratch, NRIOS_S3_FLASH_ELF="0",
                           NRIOS_LX6_JOURNAL="1" if lx6_journal else "0")
        subprocess.run(command, env=environment, check=True)
        merged = directory / "merged.bin"
        partitions = PARTITIONS["esp32s3"] if lx6_journal else PARTITIONS[chip]
        subprocess.run(
            [os.environ.get("ESPFLASH", "espflash"), "save-image", "--chip", chip,
             "--flash-size", "4mb", "--flash-mode", "dout", "--partition-table-offset", "0x8000",
             "--partition-table", PORT / partitions, "--merge", directory / "nrios-qemu.elf", merged],
            check=True,
        )
        image = bytearray(merged.read_bytes())
    if len(image) != SIZE:
        raise ValueError(f"Expected a {SIZE}-byte merged flash image, got {len(image)}")
    return image


def mark_journal(image, *, signed, lx6=False):
    if image[MARKER_ADDRESS:MARKER_ADDRESS + RESERVED_SIZE] != b"\xff" * RESERVED_SIZE:
        raise ValueError("Merged flash image overlaps the reserved journal region")
    if lx6:
        marker = LX6_SIGNED_MARKER if signed else LX6_MARKER
    else:
        marker = SIGNED_MARKER if signed else MARKER
    image[MARKER_ADDRESS:MARKER_ADDRESS + len(marker)] = marker


def create_bootable(chip, path, public_key, *, lx6_journal=False):
    if path.exists():
        raise FileExistsError(f"Image already exists: {path}")
    image = build_image(chip, public_key, lx6_journal)
    if chip == "esp32s3" or lx6_journal:
        mark_journal(image, signed=public_key is not None, lx6=lx6_journal)
    with path.open("xb") as file:
        file.write(image)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--chip", required=True, choices=PARTITIONS)
    parser.add_argument("--signed-public-key", type=Path, help="accept only signed NriOS applications")
    parser.add_argument("--lx6-journal", action="store_true", help="reserve a persistent application journal on ESP32 LX6")
    parser.add_argument("image", type=Path)
    args = parser.parse_args()
    if args.lx6_journal and args.chip != "esp32":
        parser.error("--lx6-journal requires --chip esp32")
    try:
        create_bootable(args.chip, args.image, args.signed_public_key, lx6_journal=args.lx6_journal)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")
