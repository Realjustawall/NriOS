#!/usr/bin/env python3
"""Verify native Thumb execution on the QEMU STM32 and AN505 profiles."""

from argparse import ArgumentParser
from contextlib import ExitStack, contextmanager
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
from unittest import TestCase

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import nrios

BUILD = ROOT / "build/stm32f100"


@contextmanager
def boot(qemu, firmware=None, *, model="stm32vldiscovery", cpu=None, for_cli=False, devices=(), gdb_port=None):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    command = [qemu, "-M", model, "-display", "none", "-monitor", "none",
               "-kernel", firmware or BUILD / "nrios-qemu.elf", "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on"]
    if cpu is not None:
        command.extend(["-cpu", cpu])
    if gdb_port is not None:
        command.extend(["-gdb", f"tcp:127.0.0.1:{gdb_port}"])
    for device in devices:
        command.extend(["-device", device])
    with tempfile.TemporaryFile() as logs:
        sim = subprocess.Popen(command, stdout=logs, stderr=logs)
        try:
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            deadline = time.monotonic() + endpoint.timeout
            with ExitStack() as connection:
                while True:
                    try:
                        fd = connection.enter_context(nrios.connection(endpoint))
                        break
                    except ConnectionRefusedError:
                        if sim.poll() is not None or time.monotonic() >= deadline:
                            raise
                        time.sleep(0.05)
                while True:
                    try:
                        nrios.transact(fd, 1, b"", 0.25, sequence=0)
                        break
                    except TimeoutError:
                        if sim.poll() is not None or time.monotonic() >= deadline:
                            raise
                if for_cli:
                    connection.close()
                    yield endpoint
                else:
                    yield lambda op, body=b"": nrios.transact(fd, op, body, endpoint.timeout)
        except BaseException:
            logs.seek(0)
            print(logs.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            if sim.poll() is None:
                sim.terminate()
                sim.wait(timeout=4)


ECM_FIXTURES = {
    "mps2-an505": (2, "an505_emulator", 9),
    "stm32vldiscovery": (13, "stm32f100_emulator", 4),
    "olimex-stm32-h405": (14, "stm32f405_emulator", 5),
}


def check_ecm_reply(request, model):
    source, _, _ = ECM_FIXTURES[model]
    assert request(27) == bytes([1, source, 0, 0, 0, 0, 0, 0])
    with TestCase().assertRaisesRegex(nrios.DeviceStatus, "invalid request"):
        request(27, b"\0")


def check_ecm_cli(args, image, model):
    # Use a second supported transport endpoint for the CLI process itself.
    with boot(args, image, model=model, for_cli=True) as endpoint:
        result = subprocess.check_output(
            [sys.executable, ROOT / "tools/nrios.py", "ecm-report", "--emulator-port",
             str(endpoint.emulator_port)],
            cwd=ROOT, text=True,
        )
        report = json.loads(result)
        assert report["application_policy"] == {
            "signed_application_policy": False, "hardware_unprivileged_mode": False,
        }
        hardware = report["hardware"]
        _, source, fields = ECM_FIXTURES[model]
        assert hardware.pop("source") == source
        assert len(hardware) == fields and all(value is None for value in hardware.values())


def package(directory, id, version, event, *, arch=4, cpu="cortex-m3", port="stm32f100"):
    elf, raw = directory / "app.elf", directory / "app.bin"
    subprocess.run(
        ["clang", "--target=arm-none-eabi", f"-mcpu={cpu}", "-mthumb", "-Os", "-ffreestanding",
         "-ffunction-sections", "-fdata-sections", "-fPIC", "-nostdlib", "-fuse-ld=lld",
         f"-Wl,--gc-sections,-T,ports/{port}/app.ld", "-Isdk", f"-DAPP_VALUE={event}",
         "examples/counter.c", "-o", str(elf)],
        cwd=ROOT, check=True,
    )
    subprocess.run(["llvm-objcopy", "-O", "binary", "-j", ".text", str(elf), str(raw)], check=True)
    return native_package(raw.read_bytes(), arch, id, version)


def native_package(data, arch, id, version, *, entry=0):
    header = struct.pack("<4sHHIIHHHH16s", b"NRA1", arch, 1, id, version, len(data), entry, 256, 0,
                         f"Thumb-{id}".encode()) + nrios.crc(data)
    return header + nrios.crc(header) + data


def check_run(request, app_id, event):
    assert struct.unpack("<iBI", request(5, struct.pack("<I", app_id))) == (event + 1, 1, event)


def check_recovery(request, arch, peer, event, *, ram=(0x20000000, 0x20042000), source_report=False):
    from unittest import TestCase

    assert_error = TestCase().assertRaisesRegex
    # Slot 1 is free. Reuse it for two independent failure modes, and
    # check that neither failure disrupts the management loop or slot 2.
    assert request(20) == b""
    if source_report:
        assert request(28) == b""
    for kind, instruction in enumerate((0xDE42, 0xE7FE), start=1):  # UDF #0x42, B to self
        code = struct.pack("<HH", instruction, 0xBF00)
        request(3, native_package(code, arch, 1, 1))
        with assert_error(ValueError, "faulted or exceeded"):
            request(5, struct.pack("<I", 1))
        detail = request(20)
        app_id, reason, pc = struct.unpack("<IBI", detail)
        assert (app_id, reason) == (1, kind)
        assert ram[0] <= pc < ram[1] and pc % 2 == 0
        if source_report:
            assert request(28) == struct.pack("<II", 1, 1) + nrios.crc(code) + b"\0\0"
        check_run(request, peer, event)
        assert request(20) == detail
        request(4, struct.pack("<I", 1))


def tasks(body, isolated=False):
    assert body[1] == isolated and len(body) == 2 + body[0] * 28
    return {
        task[0]: task[1:]
        for task in struct.iter_unpack("<IBiIIIHBI", body[2:])
    }


def check_scheduler(request, arch, returning, *, isolated=False, source_report=False):
    from unittest import TestCase

    assert_error = TestCase().assertRaisesRegex
    id1, id2 = struct.pack("<I", 1), struct.pack("<I", 2)

    def heartbeat(app_id, event):
        # Push, call the ABI event callback, then remain runnable indefinitely.
        return native_package(
            struct.pack("<6H", 0xB510, 0x4603, 0x4608, 0x2100 | event, 0x4798, 0xE7FE),
            arch, app_id, 1,
        )

    def snapshot(op=9, payload=b""):
        return tasks(request(op, payload), isolated)

    def wait_for(ready, timeout=4):
        deadline = time.monotonic() + timeout
        latest = {}
        while time.monotonic() < deadline:
            latest = snapshot()
            if ready(latest):
                return latest
            time.sleep(0.01)
        raise AssertionError(f"Scheduler state never reached: {latest}")

    assert snapshot() == {}
    first = heartbeat(1, 21)
    second = heartbeat(2, 42)
    request(3, first)
    request(3, second)
    request(10, id1)
    both = snapshot(10, id2)
    assert both[1][0] == both[2][0] == 1
    with assert_error(ValueError, "running or task slots"):
        request(3, first)
    with assert_error(ValueError, "running or task slots"):
        request(4, id2)
    with assert_error(ValueError, "running or task slots"):
        request(5, id1)
    both = wait_for(lambda state: all(state[id][5] > 0 and state[id][6] for id in (1, 2)))
    assert both[1][7] == 21 and both[2][7] == 42
    assert snapshot(11, id1)[1][0] == 4
    request(4, id1)
    faulting = native_package(struct.pack("<HH", 0xDE42, 0xBF00), arch, 1, 1)
    request(3, faulting)
    request(10, id1)
    record = wait_for(lambda state: state[1][0] == 3)
    assert record[1][2] == 1 and record[2][0] == 1 and record[2][7] == 42
    if source_report:
        assert request(28) == struct.pack("<II", 1, 1) + nrios.crc(faulting[48:]) + b"\0\0"
    # QEMU can finish the 1,000 emulated slices more slowly on a busy host.
    latest = wait_for(lambda state: state[2][0] == 5, timeout=15)
    assert latest[2][2] == 2 and latest[2][5] == 1000
    assert struct.unpack("<IBI", request(20))[:2] == (2, 2)

    request(3, returning)
    request(10, id2)
    exited = wait_for(lambda state: state[2][0] == 2)[2]
    assert exited[1] == 203 and exited[6:] == (1, 202)


def test(qemu, model="stm32vldiscovery"):
    if model == "mps2-an505":
        expected = (10, 1, 2, 2048, 2048, 0, 32768, 0)
        target = dict(arch=10, cpu="cortex-m33", port="rp2040")
        directory = ROOT / "build/rp2350"
        label = "Cortex-M33 (AN505 CPU fixture for RP2350 ARM)"
    elif model == "olimex-stm32-h405":
        expected = (7, 1, 2, 2048, 2048, 1048576, 131072, 0)
        target = dict(arch=7, cpu="cortex-m4", port="rp2040")
        directory = ROOT / "build/stm32f405"
        label = "STM32F405"
    else:
        expected = (4, 1, 2, 768, 512, 131072, 8192, 0)
        target = {}
        directory = BUILD
        label = "STM32F100RB"
    arch = expected[0]
    is_an505 = model == "mps2-an505"
    firmware = directory / ("nrios-an505.elf" if is_an505 else "nrios-qemu.elf")
    with tempfile.TemporaryDirectory(prefix="thumb-", dir=directory) as work:
        path = Path(work)
        a = package(path, 1, 1, 101, **target)
        b = package(path, 2, 1, 202, **target)
        update = package(path, 1, 2, 301, **target)
    with boot(qemu, firmware, model=model) as request:
        assert nrios.INFO.unpack(request(1)) == expected
        check_ecm_reply(request, model)
        if model == "olimex-stm32-h405":
            with TestCase().assertRaisesRegex(ValueError, "unknown operation"):
                request(6)
        if is_an505:
            with TestCase().assertRaisesRegex(ValueError, "incompatible architecture or ABI"):
                request(3, native_package(a[48:], 6, 1, 1))
        first = request(3, a)
        second = request(3, b)
        assert request(2) == b"\2" + first + second
        check_run(request, 1, 101)
        check_run(request, 2, 202)
        replaced = request(3, update)
        assert request(2) == b"\2" + replaced + second
        check_run(request, 1, 301)
        request(4, struct.pack("<I", 1))
        assert request(2) == b"\1" + second
        check_run(request, 2, 202)
        ram = (0x30000000, 0x30008000) if is_an505 else (0x20000000, 0x20042000)
        check_recovery(request, arch, 2, 202, ram=ram, source_report=not is_an505)
    with boot(qemu, firmware, model=model) as request:
        assert request(2) == b"\0"
        check_scheduler(request, arch, b, source_report=not is_an505)
    check_ecm_cli(qemu, firmware, model)
    print(f"{label}: native Thumb lifecycle, HardFault, budget and two-task scheduling passed in QEMU")


def check_i2c_modules(request, sda, scl, *, signed=False):
    from unittest import TestCase

    check = TestCase().assertRaisesRegex
    assert request(13) == bytes([sda, scl, 16, 16, 0])
    assert request(23) == bytes([0x76, 0x77])
    assert request(25) == bytes([0x3c, 0x3d, 128, 64, 16])
    commands = [(14, b"\x76\x01\x01\xd0"), (24, b"\x77"), (26, b"\x3d\x01\x01AB")]
    if signed:
        for operation, payload in commands:
            with check(nrios.DeviceStatus, "signed deployment"):
                request(operation, payload)
        assert request(13)[4] == 0
        return
    for operation, payload in [(14, b"\x76\x00\x00"), (24, b"\x75"), (26, b"\x3c\x01\x00\x7f")]:
        with check(nrios.DeviceStatus, "invalid request"):
            request(operation, payload)
    assert request(13)[4] == 0
    # The board models lack GPIO line levels. Each request must time out
    # and leave the management connection usable.
    for operation, payload in commands:
        with check(nrios.DeviceStatus, "I²C transaction timed out"):
            request(operation, payload)
    assert request(13)[4] == 1


def test_f100_modules(qemu, firmware):
    check = TestCase().assertRaisesRegex
    with tempfile.TemporaryDirectory() as work:
        returning = package(Path(work), 2, 1, 202)
    with boot(qemu, firmware) as request:
        check_ecm_reply(request, "stm32vldiscovery")
        assert nrios.INFO.unpack(request(1)) == (4, 1, 2, 768, 512, 131072, 8192, 0)
        check_i2c_modules(request, 0x17, 0x16)
        assert request(21) == struct.pack("<5BI", 0x1d, 0x1f, 0x1e, 0x1c, 32, 1_000_000)
        for mode in range(4):
            assert request(22, bytes([mode]) + bytes(range(32))) == bytes(32)
        for invalid in (b"\0", b"\x04\xff", b"\0" + bytes(33)):
            with check(nrios.DeviceStatus, "invalid request"):
                request(22, invalid)
        assert request(17) == bytes([0x20, 12, 2])
        for _ in range(2):
            with check(nrios.DeviceStatus, "ADC conversion failed"):
                request(18)
        with check(nrios.DeviceStatus, "unknown operation"):
            request(15)  # TIM3 output is unmodeled on this machine.
        # Bus operations and application dispatch share SysTick on F100.
        check_scheduler(request, 4, returning)
    with boot(qemu, firmware, devices=("n25q032,bus=ssi",)) as request:
        response = request(22, b"\x00\x9f\x00\x00\x00")
        # QEMU 10 advances the SSI device on each DR read as well as a write.
        # The fixed model keeps all three JEDEC ID bytes in the expected order.
        assert response in (b"\x20\x16\x00\x00", b"\x00\x20\xba\x16"), response.hex()
    print("STM32F100RB module fixture: SPI2 device response, ADC/I²C timeouts and subsequent native scheduling passed")


def test_f405_modules(qemu, firmware, *, signed=False):
    import unittest

    check = unittest.TestCase().assertRaisesRegex
    with boot(qemu, firmware, model="olimex-stm32-h405") as request:
        check_ecm_reply(request, "olimex-stm32-h405")
        assert request(12)[0] == signed
        assert request(21) == struct.pack("<5BI", 5, 7, 6, 4, 32, 1_000_000)
        assert request(15) == struct.pack("<BHBB", 0x16, 1_000, 0, 0)
        assert request(17) == bytes([0x10, 12, 2])
        check_i2c_modules(request, 0x19, 0x18, signed=signed)
        with check(nrios.DeviceStatus, "unknown operation"):
            request(6)  # GPIO electrical state is unmodeled by this fixture.
        if signed:
            with check(nrios.DeviceStatus, "signed deployment"):
                request(22, b"\x00\x9f")
            with check(nrios.DeviceStatus, "signed deployment"):
                request(16, b"\x80")
            assert request(15) == struct.pack("<BHBB", 0x16, 1_000, 0, 0)
        else:
            for mode in range(4):
                # The SSI bus has no target wired to the board's unmodeled CS pin.
                assert request(22, bytes([mode]) + bytes(range(32))) == bytes(32)
            for invalid in (b"\0", b"\x04\xff", b"\0" + bytes(33)):
                with check(nrios.DeviceStatus, "invalid request"):
                    request(22, invalid)
            for duty in (0, 1, 128, 255, 0):
                expected = struct.pack("<BHBB", 0x16, 1_000, duty, 1)
                assert request(16, bytes([duty])) == expected
                assert request(15) == expected
        # QEMU does not raise ADC EOC. The driver reports a bounded failure and
        # handles the next request without rebooting.
        for _ in range(2):
            with check(nrios.DeviceStatus, "ADC conversion failed"):
                request(18)
            assert request(17) == bytes([0x10, 12, 2])
        if not signed:
            assert request(22, b"\x03\xa5") == b"\0"
    print("STM32F405 module fixture: SPI, PWM, ADC/I²C timeout recovery, module discovery and signed policy passed")


def test_flash_protection(qemu, model, gdb):
    f405 = model == "olimex-stm32-h405"
    chip = "stm32f405" if f405 else "stm32f100"
    triple = "thumbv7em-none-eabi" if f405 else "thumbv7m-none-eabi"
    target = dict(arch=7, cpu="cortex-m4", port="rp2040") if f405 else {}
    register = 0 if f405 else 4
    clear = 0x0fffaa00 if f405 else 0xffffffff
    protected = clear & ~(1 << (24 if f405 else 16))
    outside_journal = clear & ~(1 << (23 if f405 else 15))

    with tempfile.TemporaryDirectory(prefix="stm32-flash-protection-") as scratch:
        path = Path(scratch)
        env = dict(os.environ, CARGO_TARGET_DIR=str(path / "target"))
        subprocess.run(
            ["cargo", "build", "--locked", "--release", "--target", triple,
             "-p", f"nrios-{chip}", "--features", "qemu-flash-protection"],
            cwd=ROOT, env=env, check=True,
        )
        firmware = path / "target" / triple / "release" / f"nrios-{chip}"
        first = package(path, 1, 1, 101, **target)
        release = package(path, 1, 2, 202, **target)
        peer = package(path, 2, 1, 303, **target)
        ident = struct.pack("<I", 1)
        with socket.socket() as listener:
            listener.bind(("127.0.0.1", 0))
            port = listener.getsockname()[1]

        def option(offset, value):
            subprocess.run([
                gdb, "-nx", "-batch", str(firmware),
                "-ex", f"target remote 127.0.0.1:{port}",
                "-ex", f"set {{unsigned int}}((char *)&NRIOS_QEMU_FLASH_OPTIONS+{offset}) = {value:#x}",
                "-ex", "detach",
            ], check=True, capture_output=True, timeout=10)

        def assert_writes_blocked(request, installed):
            for operation, data in ((3, release), (3, peer), (4, ident)):
                with TestCase().assertRaises(nrios.DeviceStatus) as error:
                    request(operation, data)
                assert error.exception.status == 28, error.exception
            with TestCase().assertRaisesRegex(nrios.DeviceStatus, "invalid request"):
                request(4)
            assert request(2) == b"\1" + installed
            check_run(request, 1, 101)
            assert tasks(request(10, ident))[1][0] in (1, 2)
            deadline = time.monotonic() + 3
            while tasks(request(9))[1][0] != 2:
                assert time.monotonic() < deadline, "read-only background execution did not finish"
                time.sleep(0.01)

        with boot(qemu, firmware, model=model, gdb_port=port) as request:
            assert nrios.hardware_report(request(27))["application_flash_write_protected"] is False
            option(register, outside_journal)
            installed = request(3, first)
            option(register, protected)
            assert nrios.hardware_report(request(27))["application_flash_write_protected"] is True
            assert_writes_blocked(request, installed)
            # Clear the fixture's protection, then verify the previously denied
            # update and deletion succeed. Real option bytes are never changed.
            option(register, clear)
            if not f405:
                option(0, 1)  # FLASH_OBR.OPTERR
                assert nrios.hardware_report(request(27))["application_flash_write_protected"] is None
                assert_writes_blocked(request, installed)
                option(0, 0)
            request(3, release)
            check_run(request, 1, 202)
            request(4, ident)
            assert request(2) == b"\0"
    print(f"{chip}: application write guard, read-only execution and recovery passed")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-arm")
    parser.add_argument("--model", default="stm32vldiscovery", choices=["stm32vldiscovery", "olimex-stm32-h405", "mps2-an505"])
    modules = parser.add_mutually_exclusive_group()
    modules.add_argument("--f100-modules", type=Path, help="Test the STM32F100RB qemu-modules image")
    modules.add_argument("--f405-modules", type=Path, help="Test the STM32F405 qemu-modules image")
    modules.add_argument("--flash-protection", action="store_true", help="Test the STM32 flash protection fixture")
    parser.add_argument("--gdb", default="gdb-multiarch")
    parser.add_argument("--signed-modules", action="store_true", help="Expect the signed policy in the module image")
    args = parser.parse_args()
    if args.flash_protection:
        if args.model == "mps2-an505":
            parser.error("--flash-protection requires a STM32 model")
        test_flash_protection(args.qemu, args.model, args.gdb)
    elif args.f100_modules:
        test_f100_modules(args.qemu, args.f100_modules)
    elif args.f405_modules:
        test_f405_modules(args.qemu, args.f405_modules, signed=args.signed_modules)
    else:
        test(args.qemu, args.model)
