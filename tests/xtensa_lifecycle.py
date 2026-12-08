#!/usr/bin/env python3
"""Exercise native Xtensa call0 packages through UART on Espressif QEMU."""

from argparse import ArgumentParser
from contextlib import contextmanager
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest

from stm32_lifecycle import ROOT, check_run, native_package, nrios, tasks
from qemu_memory import StackProbe

BUILD = ROOT / "build/esp32xtensa"
HEARTBEAT_STACK_BYTES = (160, 96)


@contextmanager
def boot(qemu, model="esp32", extra=(), *, firmware=None, stack_probe=None, rom_boot=False):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
        if stack_probe is not None:
            with socket.socket() as debugger:
                debugger.bind(("127.0.0.1", 0))
                gdb_port = debugger.getsockname()[1]
    directory = BUILD if model == "esp32" else ROOT / "build/esp32s3xtensa"
    command = [qemu, "-M", model, "-display", "none", "-monitor", "none"]
    if not rom_boot:
        command.extend(["-kernel", firmware or directory / "nrios-qemu.elf"])
    command.extend(["-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on", *extra])
    if stack_probe is not None:
        command.extend(["-S", "-gdb", f"tcp:127.0.0.1:{gdb_port}"])
    with tempfile.TemporaryFile() as logs, subprocess.Popen(command, stdout=logs, stderr=logs) as sim:
        try:
            if stack_probe is not None:
                stack_probe.paint(gdb_port)
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=0.5)
            deadline = time.monotonic() + 10
            while True:
                try:
                    with nrios.connection(endpoint) as fd:
                        info = nrios.transact(fd, 1, b"", endpoint.timeout)
                    if nrios.INFO.unpack(info)[0] != (8 if model == "esp32" else 9):
                        raise ValueError(f"Expected {model} after boot")
                    break
                except OSError as error:
                    if sim.poll() is not None:
                        raise RuntimeError(f"{model} QEMU exited before the UART handshake (status {sim.returncode})") from error
                    if time.monotonic() >= deadline:
                        raise
                    time.sleep(0.1)
            yield port
            if stack_probe is not None:
                stack_probe.capture()
        except BaseException:
            logs.seek(0)
            print(logs.read().decode(errors="replace")[-2000:])
            raise
        finally:
            sim.terminate()
            sim.wait(timeout=5)


def compile_package(compiler, directory, source, app_id, version, arch, extra=()):
    elf, raw = directory / "app.elf", directory / "app.bin"
    subprocess.run(
        [compiler, "-mabi=call0", "-mno-longcalls", "-fno-use-linker-plugin", "-nostdlib",
         "-ffreestanding", "-fPIC", "-fno-builtin", "-falign-functions=4", "-ffunction-sections",
         "-fdata-sections", "-Os", "-Isdk", *extra,
         "-Wl,--gc-sections,-T,ports/esp32xtensa/app.ld", source, "-o", elf],
        cwd=ROOT, check=True,
    )
    objcopy = compiler.removesuffix("gcc") + "objcopy"
    subprocess.run([objcopy, "-O", "binary", "-j", ".text", elf, raw], check=True)
    entry, = struct.unpack_from("<I", elf.read_bytes(), 24)
    return native_package(raw.read_bytes(), arch, app_id, version, entry=entry)


def package(compiler, directory, app_id, version, event, *, arch):
    return compile_package(compiler, directory, "examples/counter.c", app_id,
                           version, arch, [f"-DAPP_VALUE={event}"])

def verify_i2c(request, model, *, signed=False):
    pins = (21, 22) if model == "esp32" else (8, 9)
    assert request(13) == bytes([*pins, 16, 16, 0])
    assert request(23) == b"\x76\x77"
    assert request(25) == b"\x3c\x3d\x80\x40\x10"
    # Signed firmware interposes before touching pins. The current QEMU
    # boards fail the latch probe and leave electrical checks to the host model.
    for op, payload in [(14, b"\x76\x01\x01\xd0"), (24, b"\x76"), (26, b"\x3c\x01\x00A")]:
        with unittest.TestCase().assertRaises(nrios.DeviceStatus) as denied:
            request(op, payload)
        assert denied.exception.status == (13 if signed else 10), denied.exception
    assert request(13) == bytes([*pins, 16, 16, 0])
    if not signed:
        for invalid in (b"", b"\x80\x00\x01", b"\x76\x00\x00", b"\x76\x02\x01\xd0"):
            with unittest.TestCase().assertRaises(nrios.DeviceStatus) as rejected:
                request(14, invalid)
            assert rejected.exception.status == 3, rejected.exception
        for op, payload in [(23, b"\x00"), (24, b"\x75"), (25, b"\x00"), (26, b"\x3c\x01\x00\n")]:
            with unittest.TestCase().assertRaises(nrios.DeviceStatus) as rejected:
                request(op, payload)
            assert rejected.exception.status == 3, rejected.exception


def verify_spi(request, model, *, signed=False):
    pins = (25, 23, 26, 27) if model == "esp32" else (12, 11, 13, 10)
    assert request(21) == struct.pack("<5BI", *pins, 32, 500_000)
    for mode in range(4):
        with unittest.TestCase().assertRaises(nrios.DeviceStatus) as rejected:
            request(22, bytes([mode, 0xa5]))
        assert rejected.exception.status == (13 if signed else 10), rejected.exception
    if not signed:
        for op, payload in [(21, b"\x00"), (22, b"\x00"), (22, b"\x04\x00"), (22, bytes(34))]:
            with unittest.TestCase().assertRaises(nrios.DeviceStatus) as rejected:
                request(op, payload)
            assert rejected.exception.status == 3, rejected.exception


def verify_pwm(request, model, *, signed=False):
    pin = 4 if model == "esp32" else 14
    idle = struct.pack("<BHBB", pin, 1000, 0, 0)
    assert request(15) == idle
    for duty in (0, 128, 255):
        with unittest.TestCase().assertRaises(nrios.DeviceStatus) as rejected:
            request(16, bytes([duty]))
        assert rejected.exception.status == (13 if signed else 10), rejected.exception
    if not signed:
        for op, body in [(15, b"\x00"), (16, b""), (16, b"\x00\x00")]:
            with unittest.TestCase().assertRaises(nrios.DeviceStatus) as invalid:
                request(op, body)
            assert invalid.exception.status == 3, invalid.exception
    assert request(15) == idle


def verify_adc(request, model):
    pin = 34 if model == "esp32" else 6
    assert request(17) == bytes([pin, 12, 2])
    for op in (17, 18):
        with unittest.TestCase().assertRaises(nrios.DeviceStatus) as invalid:
            request(op, b"\x00")
        assert invalid.exception.status == 3
    # The RTC SAR ADC conversion is unmodeled on these QEMU targets.
    for _ in range(2):
        with unittest.TestCase().assertRaises(nrios.DeviceStatus) as stalled:
            request(18)
        assert stalled.exception.status == 19


def verify_ecm(request, model, *, set_flags=0):
    s3 = model == "esp32s3"
    source, known = (8, 0x0385) if s3 else (7, 0x0085)
    response = request(27)
    assert response == struct.pack("<BBHHBB", 1, source, known, set_flags, 0, 0), response
    fields = nrios.hardware_report(response)
    assert fields["source"] == ("esp32s3_efuse" if s3 else "esp32_efuse")
    assert fields["boot_mode"] is None and fields["chained_boot"] is None
    pins = "pad_jtag_disable_fuse" if s3 else "jtag_disable_fuse"
    for flag, name in [(1, "secure_boot_fuse"), (4, pins), (0x80, "flash_encryption")]:
        assert fields[name] == bool(set_flags & flag), fields
    if s3:
        assert fields["usb_jtag_disable_fuse"] == bool(set_flags & 0x100)
        assert fields["soft_jtag_disabled_by_fuses"] == bool(set_flags & 0x200)
    with unittest.TestCase().assertRaises(nrios.DeviceStatus) as rejected:
        request(27, b"\x00")
    assert rejected.exception.status == 3, rejected.exception


def verify_efuse_fixture(qemu, model):
    fixtures = [
        (0x0385, ((4, (1 << 19) | (1 << 16)), (8, 7 << 18), (12, (1 << 20) | (1 << 22)))),
        (0, ((4, 3 << 16), (8, 3 << 18), (12, (1 << 21) | (1 << 23)))),
    ] if model == "esp32s3" else [
        (0x0085, ((0, 0x7f << 20), (0x14, 0xf << 28), (0x18, (1 << 4) | (1 << 6)))),
        (1, ((0, 3 << 20), (0x18, 1 << 5))),
    ]
    with tempfile.TemporaryDirectory(prefix="xtensa-efuse-") as directory:
        image = Path(directory) / "emulated-efuse.bin"
        for expected, words in fixtures:
            # Populate only a disposable QEMU backing file. The firmware
            # and protocol have no operation for modifying these registers.
            data = bytearray(512)
            for offset, word in words:
                struct.pack_into("<I", data, offset, word)
            image.write_bytes(data)
            extra = ["-drive", f"if=none,id=efuse,format=raw,file={image}",
                     "-global", f"driver=nvram.{model}.efuse,property=drive,value=efuse"]
            with boot(qemu, model, extra) as port:
                endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
                with nrios.connection(endpoint) as fd:
                    def request(op, payload=b""):
                        return nrios.transact(fd, op, payload, endpoint.timeout)
                    verify_ecm(request, model, set_flags=expected)
                    assert request(12) == b"\0\0"
                summary = nrios.ecm_report(endpoint)
                assert summary["application_policy"] == {
                    "signed_application_policy": False, "hardware_unprivileged_mode": False,
                }
                assert summary["hardware"]["flash_encryption"] == bool(expected & 0x80)
            assert image.read_bytes() == data


def heartbeat(compiler, directory, arch, app_id, event_base, shift):
    # The hardware loop and SAR differ across peers. Long batches cross
    # timer slices. The callback pointer lives in a register and the event
    # sequence lives on the application's own stack.
    source = directory / f"heartbeat-{app_id}.S"
    stack_bytes = HEARTBEAT_STACK_BYTES[app_id - 1]
    source.write_text(f"""
    .section .text.nrios_app_main,"ax",@progbits
    .balign 4
    .global nrios_app_main
nrios_app_main:
    movi a10, {stack_bytes}
    sub a1, a1, a10
    movi a10, 0x5a
    s8i a10, a1, 0
    s32i a0, a1, 8
    mov a12, a2
    mov a13, a3
    movi a8, {event_base}
    s32i a8, a1, 4
next_event:
    movi a9, 120000
    movi a10, 224
    movi a11, 0
    ssai {shift}
    loop a9, finished_loop
    srl a8, a10
    add a11, a11, a8
finished_loop:
    movi a9, {120000 * (224 >> shift)}
    bne a11, a9, bad_context
    l32i a8, a1, 4
    addi a8, a8, 1
    s32i a8, a1, 4
    mov a2, a13
    mov a3, a8
    callx0 a12
    j next_event
bad_context:
    ill
""")
    return compile_package(compiler, directory, source, app_id, 1, arch)


def verify_scheduler(request, arch, first, second, returning, *, stack_probe=None):
    id1, id2 = struct.pack("<I", 1), struct.pack("<I", 2)
    expect_error = unittest.TestCase().assertRaisesRegex

    def wait_for(ready, timeout=6):
        deadline = time.monotonic() + timeout
        snapshot = {}
        while time.monotonic() < deadline:
            snapshot = tasks(request(9))
            if ready(snapshot):
                return snapshot
            time.sleep(0.01)
        raise AssertionError(f"Scheduler state never reached: {snapshot}")

    assert tasks(request(9)) == {}
    request(3, first)
    request(3, second)
    request(10, id1)
    both = tasks(request(10, id2))
    assert both[1][0] == both[2][0] == 1
    for op, payload in ((3, first), (4, id2), (5, id1), (10, id1)):
        with expect_error(ValueError, "running or task slots"):
            request(op, payload)
    both = wait_for(lambda state: all(state[id][5] >= 2 and state[id][6] for id in (1, 2)))
    assert both[1][0] == both[2][0] == 1
    assert 101 <= both[1][7] <= 108 and 201 <= both[2][7] <= 208
    assert both[1][3] != both[2][3]
    if stack_probe is not None:
        # Subsequent dispatches replace these apps and clear their slot stacks.
        stack_probe.capture()
    assert tasks(request(11, id1))[1][0] == 4
    request(4, id1)
    request(3, native_package(b"\0" * 4, arch, 1, 1))
    request(10, id1)
    faulted = wait_for(lambda state: state[1][0] == 3)
    assert faulted[2][0] == 1 and faulted[2][5] >= both[2][5]
    assert struct.unpack("<IBI", request(20))[:2] == (1, 1)
    assert request(28) == struct.pack("<II", 1, 1) + nrios.crc(b"\0" * 4) + b"\0\0"

    # The emulator may run well below the target clock during host builds.
    ended = wait_for(lambda state: state[2][0] == 5, timeout=20)[2]
    assert ended[2] == 4 and ended[5] == 1000 and ended[7] == 208
    assert struct.unpack("<IBI", request(20))[:2] == (2, 2)

    request(3, returning)
    request(10, id2)
    exited = wait_for(lambda state: state[2][0] == 2)[2]
    assert exited[1] == 203 and exited[6:] == (1, 202)


def test(qemu, compiler, model, *, gdb=None, nm="llvm-nm", flash=None):
    if model == "esp32":
        build, arch, sram, code, managed_pins = BUILD, 8, 532480, 0x40088000, (18, 19)
    else:
        build, arch, sram, code, managed_pins = ROOT / "build/esp32s3xtensa", 9, 524288, 0x40380000, (4, 5)
    probe = StackProbe(build / "nrios-qemu.elf", gdb, nm, xtensa=True) if gdb else None
    extra = ["-drive", f"file={flash},if=mtd,format=raw"] if flash else []
    first_pin, second_pin = managed_pins
    with tempfile.TemporaryDirectory(prefix="xtensa-") as directory:
        path = Path(directory)
        first = package(compiler, path, 1, 1, 101, arch=arch)
        other = package(compiler, path, 2, 1, 202, arch=arch)
        update = package(compiler, path, 1, 2, 301, arch=arch)
        heartbeat_a = heartbeat(compiler, path, arch, 1, 100, 3)
        heartbeat_b = heartbeat(compiler, path, arch, 2, 200, 5)
    with boot(qemu, model, extra, stack_probe=probe, rom_boot=flash is not None) as port:
        endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
        with nrios.connection(endpoint) as fd:
            def request(op, body=b""):
                return nrios.transact(fd, op, body, endpoint.timeout)

            assert nrios.INFO.unpack(request(1)) == (arch, 1, 2, 2048, 2048, 0, sram, 0)
            assert request(12) == b"\0\0"
            assert request(2) == b"\0"
            assert request(28) == b""
            with unittest.TestCase().assertRaisesRegex(nrios.DeviceStatus, "invalid request"):
                request(28, b"\0")
            try:
                pins = request(6)
            except ValueError as error:
                assert "unknown operation" in str(error)
            else:
                assert pins == bytes([2, first_pin, 0, 0, 0, 0, second_pin, 0, 0, 0, 0])
                assert request(7, bytes([first_pin, 2, 1, 0]))[1:6] == bytes([first_pin, 2, 1, 0, 1])
                assert request(8, bytes([first_pin, 0]))[1:6] == bytes([first_pin, 2, 1, 0, 0])
                assert request(7, bytes([second_pin, 1, 0, 0]))[6:] == bytes([second_pin, 1, 0, 0, 0])
            verify_i2c(request, model)
            verify_spi(request, model)
            verify_pwm(request, model)
            verify_adc(request, model)
            verify_ecm(request, model)
            a, b = request(3, first), request(3, other)
            assert request(2) == b"\2" + a + b
            check_run(request, 1, 101)
            check_run(request, 2, 202)
            assert request(2) == b"\2" + request(3, first) + b
            replaced = request(3, update)
            assert request(2) == b"\2" + replaced + b
            check_run(request, 1, 301)
            wrong_target = native_package(b"\0" * 4, 4, 1, 2)
            expect_error = unittest.TestCase().assertRaisesRegex
            with expect_error(ValueError, "incompatible architecture"):
                request(3, wrong_target)
            bad_crc = update[:-1] + bytes([update[-1] ^ 1])
            with expect_error(ValueError, "integrity"):
                request(3, bad_crc)
            id1 = struct.pack("<I", 1)
            for reason, instruction in [(1, b"\x00\x00\x00\x00"), (2, b"\x06\xff\xff\x00")]:
                request(3, native_package(instruction, arch, 1, 3))
                with expect_error(ValueError, "faulted or exceeded"):
                    request(5, id1)
                app, recorded, pc = struct.unpack("<IBI", request(20))
                assert (app, recorded) == (1, reason)
                assert code <= pc < code + 2048
                location = request(28)
                assert location == struct.pack("<II", 1, 3) + nrios.crc(instruction) + struct.pack("<H", pc - code)
                check_run(request, 2, 202)
            request(3, update)
            assert request(28) == location
            request(4, id1)
            assert request(2) == b"\1" + b
    with boot(qemu, model, extra, stack_probe=probe, rom_boot=flash is not None) as port:
        endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
        with nrios.connection(endpoint) as fd:
            assert nrios.transact(fd, 2, b"", endpoint.timeout) == b"\0"
            verify_scheduler(lambda op, body=b"": nrios.transact(fd, op, body, endpoint.timeout),
                             arch, heartbeat_a, heartbeat_b, other, stack_probe=probe)
    if probe is not None:
        lifecycle, concurrent, recovery = probe.samples
        capacity = probe.kernel_top - probe.kernel_bottom
        assert all(0 < sample[0] < capacity for sample in probe.samples), probe.samples
        assert all(allocated <= written <= 512 for allocated, written in
                   zip(HEARTBEAT_STACK_BYTES, concurrent[1:], strict=True)), concurrent
        probe.print_capacity(model, capacity)
        print(f"  Volatile lifecycle and modules: {lifecycle[0]}")
        print(f"  Concurrent apps: {concurrent[0]}, {concurrent[1]}, {concurrent[2]}")
        print(f"  Fault and budget recovery: {recovery[0]}")
    verify_efuse_fixture(qemu, model)
    print(f"{model.upper()} QEMU: lifecycle, task recovery, execution budget and read-only eFuse report passed")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-xtensa")
    parser.add_argument("--model", default="esp32", choices=["esp32", "esp32s3"])
    parser.add_argument("--gcc")
    parser.add_argument("--measure-stack", action="store_true")
    parser.add_argument("--gdb", help="Espressif GDB with Python support (defaults to the chip's GDB)")
    parser.add_argument("--nm", default="llvm-nm")
    parser.add_argument("--studio", action="store_true", help="test the Studio C, C++ and Assembly builds")
    parser.add_argument("--rom-boot", action="store_true", help="test the LX6 ROM boot path from emulated SPI flash")
    args = parser.parse_args()
    if args.rom_boot and (args.model != "esp32" or args.measure_stack):
        parser.error("--rom-boot requires esp32 and cannot be combined with --measure-stack")
    gcc_variable = "NRIOS_XTENSA_GCC" if args.model == "esp32" else "NRIOS_XTENSA_S3_GCC"
    gcc = args.gcc or os.environ.get(gcc_variable, f"xtensa-{args.model}-elf-gcc")
    gdb = (args.gdb or f"xtensa-{args.model}-elf-gdb") if args.measure_stack else None
    env = dict(os.environ, **{gcc_variable: gcc})
    with tempfile.TemporaryDirectory(prefix="xtensa-lifecycle-") as scratch:
        flash = None
        if args.rom_boot:
            flash = Path(scratch) / "esp32.bin"
            command = [sys.executable, ROOT / "ports/esp32xtensa/flash_image.py", "--chip", args.model, flash]
            subprocess.run(command, env=env, check=True)
            initial_image = flash.read_bytes()
            assert subprocess.run(command, env=env, capture_output=True).returncode == 1
        test(args.qemu, gcc, args.model, gdb=gdb, nm=args.nm, flash=flash)
        if args.studio:
            extra = ["-drive", f"file={flash},if=mtd,format=raw"] if flash else []
            with boot(args.qemu, args.model, extra, rom_boot=args.rom_boot) as port:
                env.update(NRIOS_TEST_ARCH="8" if args.model == "esp32" else "9",
                           NRIOS_TEST_PORT=str(port))
                subprocess.run(
                    ["cargo", "test", "--locked", "--release", "-p", "nrios-studio",
                     "native_studio_secondary_target", "--", "--ignored", "--nocapture"],
                    cwd=ROOT, env=env, check=True,
                )
        if flash is not None:
            assert flash.read_bytes() == initial_image
