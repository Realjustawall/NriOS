#!/usr/bin/env python3
"""Verify signed ESP32 and ESP32-S3 profiles with ephemeral Ed25519 keys."""

from argparse import ArgumentParser
import base64
from contextlib import contextmanager
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest

from stm32_lifecycle import tasks
from xtensa_lifecycle import (
    ROOT, boot, check_run, native_package, nrios, package, verify_adc,
    verify_ecm, verify_i2c, verify_pwm, verify_spi,
)
from xtensa_persistence import protected_fuses
from qemu_memory import StackProbe

FLASH_CREATOR = ROOT / "ports/esp32xtensa/create-s3-flash.py"
BOOT_IMAGE = ROOT / "ports/esp32xtensa/flash_image.py"
SIGNER = ROOT / "tools/signed-app.py"
BUILDER = ROOT / "ports/esp32xtensa/build.sh"
BANK_START = 0x301000
SECTOR = 4096


def build(args, public, output):
    variable = "NRIOS_XTENSA_GCC" if args.model == "esp32" else "NRIOS_XTENSA_S3_GCC"
    env = dict(os.environ, NRIOS_SIGNED_OUTPUT_DIR=str(output), **{variable: args.gcc})
    subprocess.run([BUILDER, args.model, "--signed", public], cwd=ROOT, env=env, check=True)
    return output / "nrios-qemu.elf"


@contextmanager
def device(args, elf, flash=None, *, stack_probe=None, extra=()):
    drives = ["-drive", f"file={flash},if=mtd,format=raw"] if flash else []
    with boot(args.qemu, args.model, [*drives, *extra], firmware=elf, stack_probe=stack_probe,
              rom_boot=args.rom_boot) as port:
        endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=10)
        with nrios.connection(endpoint) as fd:
            yield lambda op, body=b"": nrios.transact(fd, op, body, endpoint.timeout)


def verify(args, path):
    arch = 8 if args.model == "esp32" else 9
    id1, id2 = struct.pack("<I", 1), struct.pack("<I", 2)
    key, other_key, public = (path / name for name in ("signing.pem", "other.pem", "public.pem"))
    for private in (key, other_key):
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", private], check=True)
    subprocess.run(["openssl", "pkey", "-in", key, "-pubout", "-out", public], check=True)
    elf = None if args.rom_boot else build(args, public, path / "firmware")
    probe = StackProbe(elf, args.gdb, args.nm, xtensa=True) if args.measure_stack else None

    def signed(label, body, signer=key):
        unsigned = path / f"{label}.nra"
        output = path / f"{label}.nrs"
        unsigned.write_bytes(body)
        subprocess.run([sys.executable, SIGNER, "sign", unsigned, signer, output], check=True)
        return output.read_bytes()

    base = package(args.gcc, path, 1, 1, 101, arch=arch)
    release_body = package(args.gcc, path, 1, 2, 202, arch=arch)
    conflict_body = package(args.gcc, path, 1, 2, 303, arch=arch)
    peer_code = package(args.gcc, path, 2, 1, 404, arch=arch)[48:]
    maximal = signed("peer", native_package(peer_code.ljust(2048, b"\0"), arch, 2, 1))
    original = signed("original", base)
    new = signed("release", release_body)
    conflict = signed("conflict", conflict_body)
    foreign = signed("foreign", release_body, other_key)
    mangled = new[:4] + bytes([new[4] ^ 16]) + new[5:]
    altered = new[:68] + conflict[68:]
    s3 = args.model == "esp32s3"
    persistent = s3 or args.lx6_journal
    flash = path / "signed-spi.bin" if args.rom_boot or persistent else None
    if args.rom_boot:
        variable = "NRIOS_XTENSA_S3_GCC" if s3 else "NRIOS_XTENSA_GCC"
        env = dict(os.environ, **{variable: args.gcc})
        image_command = [sys.executable, BOOT_IMAGE, "--chip", args.model, "--signed-public-key"]
        journal_option = ["--lx6-journal"] if args.lx6_journal else []
        subprocess.run([*image_command, public, *journal_option, flash], env=env, check=True)
    elif persistent:
        subprocess.run([sys.executable, FLASH_CREATOR, "--signed", flash], check=True)
    if flash is not None:
        pristine = flash.read_bytes()

    reject = unittest.TestCase().assertRaisesRegex
    with device(args, elf, flash, stack_probe=probe) as request:
        assert request(12) == b"\1\0"
        verify_ecm(request, args.model)
        verify_i2c(request, args.model, signed=True)
        verify_spi(request, args.model, signed=True)
        verify_pwm(request, args.model, signed=True)
        verify_adc(request, args.model)
        assert nrios.INFO.unpack(request(1))[-1] == (16384 if persistent else 0)
        for invalid in (base, foreign, mangled, altered):
            with reject(ValueError, "signed deployment"):
                request(3, invalid)
        request(3, original)
        check_run(request, 1, 101)
        updated = request(3, new)
        assert request(3, new) == updated
        for rejected in (original, conflict):
            with reject(ValueError, "rollback"):
                request(3, rejected)
        for op, data in [(4, id1), (7, b"\x04\x02\x01\x00"), (8, b"\x04\x01")]:
            with reject(ValueError, "signed deployment"):
                request(op, data)
        second = request(3, maximal)
        check_run(request, 1, 202)
        check_run(request, 2, 404)
        request(10, id2)
        deadline = time.monotonic() + 3
        while True:
            state = tasks(request(9))[2]
            if state[0] != 1:
                assert state[0] == 2 and state[1] == 405 and state[7] == 404
                break
            assert time.monotonic() < deadline, state
            time.sleep(0.01)

    if persistent:
        with device(args, elf, flash, stack_probe=probe) as request:
            assert request(2) == b"\2" + updated + second
            with reject(ValueError, "rollback"):
                request(3, original)
            check_run(request, 1, 202)
            check_run(request, 2, 404)

        development = path / "development-spi.bin"
        if args.rom_boot:
            marker = BANK_START - SECTOR
            development_marker = b"NRIOS-S3-JOURNAL" if s3 else b"NRIOS-LX-JOURNAL"
            development.write_bytes(pristine[:marker] + development_marker + pristine[marker + len(development_marker):])
        else:
            subprocess.run([sys.executable, FLASH_CREATOR, development], check=True)
        untouched = development.read_bytes()
        with device(args, elf, development, stack_probe=probe) as request:
            assert nrios.INFO.unpack(request(1))[-1] == 0
            request(3, original)
            check_run(request, 1, 101)
        assert development.read_bytes() == untouched

        # Substitute a validly framed package from a different signer.
        # The signed marker and CRCs remain valid, so mount must detect
        # the failed signature before offering the older app.
        tampered = path / "tampered-spi.bin"
        tampered_data = bytearray(flash.read_bytes())
        at = BANK_START + SECTOR
        assert len(new) == len(foreign)
        tampered_data[at + 20:at + 20 + len(foreign)] = foreign
        tampered_data[at + 12:at + 16] = nrios.crc(foreign)
        tampered_data[at + 16:at + 20] = nrios.crc(tampered_data[at:at + 16])
        tampered.write_bytes(tampered_data)
        with device(args, elf, tampered, stack_probe=probe) as request:
            assert request(2) == b"\0"
            with reject(ValueError, "storage"):
                request(3, original)
        assert tampered.read_bytes() == tampered_data
        final = flash.read_bytes()
        bank_end = BANK_START + SECTOR * 4
        assert final[:BANK_START] == pristine[:BANK_START]
        assert final[bank_end:] == pristine[bank_end:]
        if s3 and not args.rom_boot:
            # Exercise fuse observations with direct ELF boot. The ROM boot
            # acceptance tests use an independent unfused QEMU flash image.
            protected = path / "protected-signed.bin"
            for extra, report_flag in protected_fuses(args.model, path):
                protected.write_bytes(final)
                with device(args, elf, protected, extra=extra) as request:
                    verify_ecm(request, args.model, set_flags=report_flag)
                    assert request(12) == b"\1\0"
                    assert nrios.INFO.unpack(request(1))[-1] == 0
                    assert request(2) == b"\0"
                    with reject(ValueError, "signed deployment"):
                        request(3, release_body)
                    request(3, new)
                    check_run(request, 1, 202)
                assert protected.read_bytes() == final
            print("esp32s3: protected flash left unchanged while RAM installs still require a signature")
    elif args.rom_boot:
        with device(args, elf, flash) as request:
            assert request(12) == b"\1\0"
            assert request(2) == b"\0"
            with reject(ValueError, "signed deployment"):
                request(3, base)
        assert flash.read_bytes() == pristine

    # Encoded identity is a prohibited low-order release key.
    weak = path / "identity.pem"
    ed25519_spki = bytes.fromhex("302a300506032b6570032100")
    identity = b"\1" + b"\0" * 31
    weak.write_bytes(b"-----BEGIN PUBLIC KEY-----\n" + base64.b64encode(ed25519_spki + identity)
                     + b"\n-----END PUBLIC KEY-----\n")
    weak_flash = None
    if args.rom_boot:
        weak_flash = path / "weak-rom.bin"
        subprocess.run([*image_command, weak, *journal_option, weak_flash], env=env, check=True)
        weak_elf = None
    else:
        weak_elf = build(args, weak, path / "weak-firmware")
    with device(args, weak_elf, weak_flash) as request:
        assert request(12) == b"\1\0"
        with reject(ValueError, "signed deployment"):
            request(3, b"NRS2" + identity + bytes(32) + base)
        assert request(2) == b"\0"
    print(f"{args.model}: Ed25519, weak-key rejection, rollback, mutation restrictions and native execution passed")
    if persistent:
        print(f"{args.model}: signed reboot storage, mode separation and tampered-journal denial passed")
    if probe is not None:
        kernel, first, second = map(max, zip(*probe.samples, strict=True))
        capacity = probe.kernel_top - probe.kernel_bottom
        assert 0 < kernel < capacity and first > 0, (kernel, first, second)
        probe.print_capacity(args.model, capacity)
        print(f"  Signed install, verification and recovery: {kernel}, {first}, {second}")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-xtensa")
    parser.add_argument("--model", default="esp32s3", choices=["esp32", "esp32s3"])
    parser.add_argument("--gcc")
    parser.add_argument("--measure-stack", action="store_true")
    parser.add_argument("--rom-boot", action="store_true", help="load the signed-app firmware through the chip's ROM")
    parser.add_argument("--lx6-journal", action="store_true", help="test persistent signed LX6 packages")
    parser.add_argument("--gdb", help="Espressif GDB with Python support (defaults to the chip's GDB)")
    parser.add_argument("--nm", default="llvm-nm")
    args = parser.parse_args()
    if args.rom_boot and args.measure_stack:
        parser.error("--rom-boot cannot be combined with --measure-stack")
    if args.lx6_journal and (args.model != "esp32" or not args.rom_boot):
        parser.error("--lx6-journal requires --model esp32 --rom-boot")
    helper = "NRIOS_XTENSA_GCC" if args.model == "esp32" else "NRIOS_XTENSA_S3_GCC"
    args.gcc = args.gcc or os.environ.get(helper, f"xtensa-{args.model}-elf-gcc")
    args.gdb = args.gdb or f"xtensa-{args.model}-elf-gdb"
    with tempfile.TemporaryDirectory(prefix="signed-xtensa-") as scratch:
        verify(args, Path(scratch))
