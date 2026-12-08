#!/usr/bin/env python3
"""Verify the Netduino2 model, not physical STM32F205RFT6 boards."""
from argparse import ArgumentParser
import json
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
from unittest import TestCase

from stm32_lifecycle import ROOT, boot, check_recovery, check_run, check_scheduler, native_package, nrios, package

BUILD = ROOT / "build/stm32f205"
MODEL = "netduino2"
ARCH = 15
MEMORY = (1024 * 1024, 128 * 1024, 0)
PROBE_INFO = (ARCH, 0, 0, 0, 0, *MEMORY)
NATIVE_INFO = (ARCH, 1, 2, 768, 512, *MEMORY)
INFO = struct.Struct("<HHBHHIII")


def verify_elf(image):
    # Check standalone ARM ELF vectors and flash/RAM footprint before QEMU.
    elf = image.read_bytes()
    assert elf[:6] == b"\x7fELF\x01\x01"
    assert struct.unpack_from("<H", elf, 18)[0] == 40
    entry, headers = struct.unpack_from("<II", elf, 24)
    assert 0x08000000 <= entry & ~1 < 0x08010000 and entry & 1
    stride, count = struct.unpack_from("<HH", elf, 42)
    vectors = None
    for i in range(count):
        kind, offset, virtual, physical, filesz, memsz, flags, alignment = struct.unpack_from(
            "<8I", elf, headers + stride * i
        )
        if kind != 1:
            continue
        if 0x08000000 <= physical < 0x08010000:
            assert physical + filesz <= 0x08010000
        assert ((0x08000000 <= virtual <= virtual + memsz <= 0x08010000)
                or (0x20000000 <= virtual <= virtual + memsz <= 0x20020000))
        if virtual == 0x08000000:
            vectors = struct.unpack_from("<II", elf, offset)
    assert vectors == (0x20020000, entry), vectors


def inspect_cli(qemu, firmware, expected_arch, expected):
    with boot(qemu, firmware, model=MODEL, for_cli=True) as endpoint:
        result = subprocess.check_output(
            [sys.executable, ROOT / "tools/nrios.py", "info", "--emulator-port", str(endpoint.emulator_port)],
            cwd=ROOT, text=True,
        )
        info = json.loads(result)
        assert info["architecture"] == expected_arch
        assert tuple(info[key] for key in ("abi", "slots", "max_code_bytes", "max_stack_bytes",
                                           "flash_bytes", "chip_sram_bytes", "app_store_bytes")) == expected[1:]


def exercise(qemu, *, studio=False):
    probe = BUILD / "nrios-probe-qemu.elf"
    runtime = BUILD / "nrios-qemu.elf"
    assert_status = TestCase().assertRaises
    for candidate in (probe, runtime):
        verify_elf(candidate)
    with boot(qemu, probe, model=MODEL) as request:
        assert INFO.unpack(request(1)) == PROBE_INFO
        for op in (3, 4, 5, 7, 37, 47):  # all write/run operations stay closed
            with assert_status(nrios.DeviceStatus) as error:
                request(op)
            assert error.exception.status in (2, 3)
        assert INFO.unpack(request(1)) == PROBE_INFO
    inspect_cli(qemu, probe, "stm32f205-netduino2-probe", PROBE_INFO)
    inspect_cli(qemu, runtime, "stm32f205-netduino2-qemu", NATIVE_INFO)
    with tempfile.TemporaryDirectory(prefix="f205-native-", dir=BUILD) as dirname:
        path = Path(dirname)
        def app(ident, version, event):
            return package(path, ident, version, event, arch=ARCH)
        a1, a2, b1 = app(1, 1, 101), app(1, 2, 111), app(2, 1, 202)
        b2 = app(2, 2, 202)
        with boot(qemu, runtime, model=MODEL) as request:
            assert INFO.unpack(request(1)) == NATIVE_INFO
            assert request(12) == b"\x00\x00"  # trusted development, not MPU isolation
            assert request(2) == b"\x00"
            different_target = native_package(b"\x01\x20\x70\x47", 4, 99, 1)
            with assert_status(nrios.DeviceStatus) as error:
                request(3, different_target)
            assert error.exception.status == 4
            request(3, a1)
            request(3, b1)
            check_run(request, 1, 101)
            request(3, a2)
            check_run(request, 1, 111)
            check_run(request, 2, 202)
            request(4, struct.pack("<I", 1))
            check_recovery(request, ARCH, 2, 202, ram=(0x20000000, 0x20020000), source_report=True)
        with boot(qemu, runtime, model=MODEL) as request:
            assert request(2) == b"\x00", "the emulator profile is intentionally volatile after reboot"
            check_scheduler(request, ARCH, b2, source_report=True)
    if studio:
        env = {**os.environ, "CARGO_PROFILE_RELEASE_LTO": "thin", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8",
               "NRIOS_TEST_ARCH": str(ARCH)}
        subprocess.run(["cargo", "test", "--locked", "--release", "-p", "nrios-studio", "--no-run"],
                       cwd=ROOT, env=env, check=True)
        for firmware, case in (
            (probe, "native_studio_netduino2_probe"),
            (runtime, "native_studio_secondary_target"),
        ):
            with boot(qemu, firmware, model=MODEL, for_cli=True) as endpoint:
                subprocess.run(
                    ["cargo", "test", "--locked", "--release", "-p", "nrios-studio",
                     case, "--", "--ignored", "--nocapture"],
                    cwd=ROOT, env={**env, "NRIOS_TEST_PORT": str(endpoint.emulator_port)}, check=True,
                )
    print("PASS Netduino2: diagnostic fence, volatile native lifecycle, two-task scheduler and recovery")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-arm")
    parser.add_argument("--studio", action="store_true")
    args = parser.parse_args()
    exercise(args.qemu, studio=args.studio)
