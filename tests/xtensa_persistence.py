#!/usr/bin/env python3
"""Exercise the Xtensa application journal against QEMU's emulated GD25Q32 SPI flash."""

from argparse import ArgumentParser
from contextlib import contextmanager
from functools import partial
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import unittest
from types import SimpleNamespace

from stm32_lifecycle import native_package
from xtensa_lifecycle import ROOT, boot, check_run, heartbeat, nrios, package, verify_scheduler
from qemu_memory import StackProbe

FLASH_SIZE = 4 * 1024 * 1024
BANK_START = 0x301000
BANK_SIZE = 4096
BANK_END = BANK_START + 4 * BANK_SIZE
MARKER_START = BANK_START - BANK_SIZE


@contextmanager
def open_uart(args, flash, *, stack_probe=None):
    extra = ["-drive", f"file={flash},if=mtd,format=raw"]
    with boot(args.qemu, args.model, extra, stack_probe=stack_probe, rom_boot=args.rom_boot) as port:
        endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
        with nrios.connection(endpoint) as fd:
            yield lambda op, body=b"": nrios.transact(fd, op, body, endpoint.timeout)


def verify(args, path):
    lx6 = args.model == "esp32"
    arch, sram = (8, 532480) if lx6 else (9, 524288)
    elf = ROOT / "build/esp32s3xtensa/nrios-qemu.elf"
    probe = StackProbe(elf, args.gdb, args.nm, xtensa=True) if args.measure_stack else None
    open_image = partial(open_uart, args, stack_probe=probe)
    raw = package(args.gcc, path, 1, 1, 101, arch=arch)
    peer_code = package(args.gcc, path, 2, 1, 202, arch=arch)[48:]
    # Exercise multiple word buffers and page boundaries with a full slot.
    peer = native_package(peer_code.ljust(2048, b"\0"), arch, 2, 1)
    updated = package(args.gcc, path, 1, 2, 301, arch=arch)
    id1, id2 = struct.pack("<I", 1), struct.pack("<I", 2)

    flash = path / "marked.bin"
    if lx6:
        create = [sys.executable, ROOT / "ports/esp32xtensa/flash_image.py", "--chip", "esp32", "--lx6-journal", flash]
    else:
        create = [sys.executable, ROOT / "ports/esp32xtensa/create-s3-flash.py", flash]
    if args.rom_boot and not lx6:
        create.append("--bootable")
    variable = "NRIOS_XTENSA_GCC" if lx6 else "NRIOS_XTENSA_S3_GCC"
    env = dict(os.environ, **{variable: args.gcc})
    subprocess.run(create, env=env, check=True)
    original_image = flash.read_bytes()
    assert subprocess.run(create, capture_output=True).returncode == 1
    assert flash.read_bytes() == original_image

    with open_image(flash) as request:
        assert nrios.INFO.unpack(request(1)) == (arch, 1, 2, 2048, 2048, FLASH_SIZE, sram, 16384)
        assert request(2) == b"\0"
        first, second = request(3, raw), request(3, peer)
        assert request(2) == b"\2" + first + second
    with open_image(flash) as request:
        check_run(request, 1, 101)
        check_run(request, 2, 202)
        new = request(3, updated)
        assert request(2) == b"\2" + new + second
    complete = flash.read_bytes()

    torn = path / "torn-header.bin"
    with torn.open("xb") as file:
        # Simulate interruption after the newer payload arrived but before
        # its journal header and CRC were fully written.
        offset = BANK_START + BANK_SIZE + 12
        file.write(complete[:offset] + b"\xff" * 8 + complete[offset + 8:])
    with open_image(torn) as request:
        assert request(2) == b"\2" + first + second
        check_run(request, 1, 101)
        check_run(request, 2, 202)
        running = native_package(b"\x06\xff\xff\x00", arch, 1, 3)  # j .
        installed = request(3, running)
        request(10, id1)
        for op, payload in ((3, updated), (4, id1)):
            with unittest.TestCase().assertRaisesRegex(ValueError, "running or task slots"):
                request(op, payload)
        request(11, id1)
    with open_image(torn) as request:
        assert request(2) == b"\2" + installed + second
        check_run(request, 2, 202)

    with open_image(flash) as request:
        assert request(2) == b"\2" + new + second
        check_run(request, 1, 301)
        request(4, id1)
    with open_image(flash) as request:
        assert request(2) == b"\1" + second
        check_run(request, 2, 202)
        request(4, id2)
    with open_image(flash) as request:
        assert request(2) == b"\0"
        if args.rom_boot:
            first = heartbeat(args.gcc, path, arch, 1, 100, 3)
            second = heartbeat(args.gcc, path, arch, 2, 200, 5)
            returning = package(args.gcc, path, 2, 2, 202, arch=arch)
            verify_scheduler(request, arch, first, second, returning)

    final = flash.read_bytes()
    assert final[:BANK_START] == original_image[:BANK_START]
    assert final[BANK_END:] == original_image[BANK_END:]

    unmarked = path / "unmarked.bin"
    if args.rom_boot:
        unmarked_data = original_image[:MARKER_START] + b"\xff" * (FLASH_SIZE - MARKER_START)
    else:
        unmarked_data = b"\xff" * FLASH_SIZE
    unmarked.write_bytes(unmarked_data)
    with open_image(unmarked) as request:
        assert nrios.INFO.unpack(request(1))[-1] == 0
        request(3, raw)
        check_run(request, 1, 101)
    assert unmarked.read_bytes() == unmarked_data
    verify_protected_flash(args, path, complete, raw, elf)
    print(f"{args.model} SPI flash: update, tombstone, interrupted commit recovery, and unmarked-image protection passed")
    if args.rom_boot:
        print(f"{args.model} ROM boot: concurrent native tasks, peer fault isolation, and execution budget passed")
    if probe is not None:
        kernel, first, second = map(max, zip(*probe.samples, strict=True))
        capacity = probe.kernel_top - probe.kernel_bottom
        assert 0 < kernel < capacity and first > 0, (kernel, first, second)
        probe.print_capacity("esp32s3", capacity)
        print(f"  Development flash journal and recovery: {kernel}, {first}, {second}")


def protected_fuses(model, path):
    if model == "esp32":
        fixtures = ((0, 1 << 20, 0x80), (0x18, 1 << 4, 1))
    else:
        fixtures = ((8, 1 << 18, 0x80), (12, 1 << 20, 1))
    for offset, bits, report_flag in fixtures:
        efuse = path / "protected-efuse.bin"
        fuse_data = bytearray(512)
        struct.pack_into("<I", fuse_data, offset, bits)
        efuse.write_bytes(fuse_data)
        extra = ["-drive", f"if=none,id=efuse,format=raw,file={efuse}",
                 "-global", f"driver=nvram.{model}.efuse,property=drive,value=efuse"]
        yield extra, report_flag
        assert efuse.read_bytes() == fuse_data


def verify_protected_flash(args, path, image, raw, elf):
    # Inject eFuse shadow bits through QEMU only. Direct ELF boot keeps the
    # test independent of the ROM's ability to boot the plaintext image.
    if args.model == "esp32" or args.rom_boot:
        output = path / "protected-kernel"
        variable = "NRIOS_XTENSA_GCC" if args.model == "esp32" else "NRIOS_XTENSA_S3_GCC"
        env = dict(os.environ, NRIOS_LX6_JOURNAL="1", NRIOS_XTENSA_FLASH_OUTPUT_DIR=str(output),
                   NRIOS_S3_FLASH_ELF="0", **{variable: args.gcc})
        subprocess.run([ROOT / "ports/esp32xtensa/build.sh", args.model], env=env, check=True)
        elf = output / "nrios-qemu.elf"
    for extra, report_flag in protected_fuses(args.model, path):
        flash = path / "protected-flash.bin"
        flash.write_bytes(image)
        drives = ["-drive", f"file={flash},if=mtd,format=raw", *extra]
        with boot(args.qemu, args.model, drives, firmware=elf) as port:
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
            with nrios.connection(endpoint) as fd:
                def request(op, body=b""):
                    return nrios.transact(fd, op, body, endpoint.timeout)
                assert struct.unpack_from("<H", request(27), 4)[0] == report_flag
                assert nrios.INFO.unpack(request(1))[-1] == 0
                assert request(2) == b"\0"
                request(3, raw)
                check_run(request, 1, 101)
        assert flash.read_bytes() == image
    print(f"{args.model}: encryption and secure-boot fuse reports disable raw journal access")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-xtensa")
    parser.add_argument("--model", default="esp32s3", choices=["esp32", "esp32s3"])
    parser.add_argument("--gcc")
    parser.add_argument("--measure-stack", action="store_true")
    parser.add_argument("--rom-boot", action="store_true", help="load the firmware and journal through the chip's ROM")
    parser.add_argument("--gdb", default="xtensa-esp32s3-elf-gdb")
    parser.add_argument("--nm", default="llvm-nm")
    args = parser.parse_args()
    if args.model == "esp32" and not args.rom_boot:
        parser.error("the LX6 journal requires --rom-boot")
    if args.rom_boot and args.measure_stack:
        parser.error("--measure-stack uses the direct ELF boot path")
    variable = "NRIOS_XTENSA_GCC" if args.model == "esp32" else "NRIOS_XTENSA_S3_GCC"
    args.gcc = args.gcc or os.environ.get(variable, f"xtensa-{args.model}-elf-gcc")
    with tempfile.TemporaryDirectory(prefix="s3-journal-") as scratch:
        verify(args, Path(scratch))
