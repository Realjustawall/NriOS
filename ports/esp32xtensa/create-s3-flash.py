#!/usr/bin/env python3
"""Create a fresh 4 MiB ESP32-S3 QEMU flash image with the NriOS journal marker."""

from argparse import ArgumentParser
from pathlib import Path
import subprocess

from flash_image import SIZE, create_bootable, mark_journal


def create(path, *, signed=False):
    image = bytearray(b"\xff") * SIZE
    mark_journal(image, signed=signed)
    with path.open("xb") as file:
        file.write(image)


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("image", type=Path)
    parser.add_argument("--bootable", action="store_true", help="include a bootloader, partition table and NriOS firmware")
    profile = parser.add_mutually_exclusive_group()
    profile.add_argument("--signed", action="store_true", help="mark a journal-only image for the signed-app profile")
    profile.add_argument("--signed-public-key", type=Path, help="build a bootable image that accepts signed applications")
    args = parser.parse_args()
    if args.bootable and args.signed:
        parser.error("use --signed-public-key with --bootable")
    if args.signed_public_key is not None and not args.bootable:
        parser.error("--signed-public-key requires --bootable")
    try:
        if args.bootable:
            create_bootable("esp32s3", args.image, args.signed_public_key)
        else:
            create(args.image, signed=args.signed)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"{error}\n")
