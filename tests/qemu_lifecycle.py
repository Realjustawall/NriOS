#!/usr/bin/env python3
"""Boot Espressif QEMU and exercise real native applications over UART."""

import argparse
import contextlib
import json
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
from unittest import TestCase

ROOT = Path(__file__).resolve().parents[1]
CLI = ROOT / "tools/nrios.py"
APPS = ROOT / "build/apps"
sys.path.insert(0, str(ROOT / "tools"))
import nrios
from stm32_lifecycle import native_package


@contextlib.contextmanager
def boot(qemu, flash, model="esp32c3", *, instruction_timing=False, stack_probe=None, efuse=None, debugger_port=None):
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
        if stack_probe is not None:
            with socket.socket() as gdb_reservation:
                gdb_reservation.bind(("127.0.0.1", 0))
                gdb_port = gdb_reservation.getsockname()[1]
    command = [
        qemu, "-M", model, "-display", "none", "-monitor", "none",
        "-drive", f"file={flash},if=mtd,format=raw",
        "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on",
    ]
    if instruction_timing:
        # Keep the GPIO SPI deadline independent of host scheduling pauses.
        command.extend(["-icount", "shift=3,sleep=off"])
    if stack_probe is not None:
        command.extend(["-S", "-gdb", f"tcp:127.0.0.1:{gdb_port}"])
    if debugger_port is not None:
        assert stack_probe is None and 1 <= debugger_port <= 65535
        command.extend(["-gdb", f"tcp:127.0.0.1:{debugger_port}"])

    if efuse is not None:
        command.extend(["-drive", f"file={efuse},if=none,format=raw,id=testefuse",
                        "-global", f"driver=nvram.{model}.efuse,property=drive,value=testefuse"])
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as log:
        process = subprocess.Popen(command, stdout=log, stderr=log)
        try:
            if stack_probe is not None:
                stack_probe.paint(gdb_port)
            deadline = time.monotonic() + 14
            while True:
                result = cli(port, "info", timeout=0.8, check=False)
                if result.returncode == 0:
                    info = json.loads(result.stdout)
                    arch = {"esp32c3": "esp32c3-rv32imc", "esp32c6": "esp32c6-rv32imac"}[model]
                    assert info["architecture"] == arch, info
                    assert info["slots"] == 2, info
                    assert info["app_store_bytes"] == 16384, info
                    print(f"Booted {model.upper()} · {info['flash_bytes']} bytes flash · {info['slots']} app slots", flush=True)
                    break
                if process.poll() is not None or time.monotonic() >= deadline:
                    raise RuntimeError(f"boot handshake failed: {result.stderr.strip()}")
                time.sleep(0.1)
            yield port
            if stack_probe is not None:
                stack_probe.capture()
        except BaseException:
            log.seek(0)
            print(log.read(), file=sys.stderr)
            raise
        finally:
            if process.poll() is None:
                process.terminate()
                try:
                    process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    process.wait(timeout=5)


def cli(port, command, *args, timeout=3.0, check=True):
    result = subprocess.run(
        [
            sys.executable, str(CLI), command, "--emulator-port", str(port),
            "--timeout", str(timeout), *(str(arg) for arg in args),
        ],
        capture_output=True, text=True, timeout=timeout + 3,
    )
    if not check:
        return result
    if result.returncode:
        raise RuntimeError(f"{command}: {result.stderr.strip()}")
    return json.loads(result.stdout)


def listed(port):
    return {entry["id"]: entry for entry in cli(port, "list")}


def check_ecm(request, model, *, flags=0):
    source = 9 if model == "esp32c3" else 10
    assert request(27) == struct.pack("<BBHHBB", 1, source, 0x0385, flags, 0, 0)
    with TestCase().assertRaises(nrios.DeviceStatus) as invalid:
        request(27, b"\x01")
    assert invalid.exception.status == 3


def check_efuse_fixture(qemu, flash, model):
    # This backing file is for QEMU only. This C3 model rejects the
    # plaintext boot image when the synthetic pad JTAG bit is set.
    efuse = flash.with_name("test-efuse.bin")
    data = bytearray(512)
    pad_jtag = model == "esp32c6"
    word1 = (1 << 16) | (1 << 9) | ((1 << 19) if pad_jtag else 0)
    struct.pack_into("<II", data, 4, word1, (3 << 18) if pad_jtag else 0)
    if model == "esp32c3":
        # Preserve the C3 model's default revision and block version fields.
        struct.pack_into("<I", data, 0x24, 0x030c0000)
        struct.pack_into("<I", data, 0x40, 1)
    efuse.write_bytes(data)
    with boot(qemu, flash, model, efuse=efuse) as port:
        endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
        with nrios.connection(endpoint) as fd:
            check_ecm(lambda op, body=b"": nrios.transact(fd, op, body, endpoint.timeout),
                      model, flags=0x0304 if pad_jtag else 0x0300)
        summary = cli(port, "ecm-report")
        assert summary["application_policy"]["signed_application_policy"] is False
        assert summary["hardware"] == {
            "source": f"{model}_efuse",
            "boot_mode": None,
            "chained_boot": None,
            "secure_boot_fuse": False,
            "pad_jtag_disable_fuse": pad_jtag,
            "flash_encryption": False,
            "usb_jtag_disable_fuse": True,
            "soft_jtag_disabled_by_fuses": True,
        }
    assert efuse.read_bytes() == data


def check_run(port, app_id, event, code):
    result = cli(port, "run", app_id)
    assert result == {"exit_code": code, "events": [event]}, result


def check_i2c_modules(request, model, *, signed=False):
    check = TestCase().assertRaisesRegex
    sda, scl = (4, 5) if model == "esp32c3" else (6, 7)
    assert request(13) == bytes([sda, scl, 16, 16, 0])
    assert request(23) == bytes([0x76, 0x77])
    assert request(25) == bytes([0x3c, 0x3d, 128, 64, 16])
    requests = [
        (14, b"\x76\x01\x01\xd0"),
        (24, b"\x76"), (24, b"\x77"),
        (52, b"\x03\x48"), (52, b"\x03\x4b"),
        (26, b"\x3c\x01\x01AB"), (26, b"\x3d\x00\x00"),
    ]
    if signed:
        for operation, payload in requests:
            with check(nrios.DeviceStatus, "signed deployment"):
                request(operation, payload)
        with check(nrios.DeviceStatus, "signed deployment"):
            request(51)
        assert request(13)[4] == 0
        return
    assert request(51) == bytes([1, 3, 1, 0x76, 0x77, 3, 2, 0x3c, 0x3d, 5, 3, 0x48, 0x4b, 2])
    for operation, payload in ((51, b"\0"), (52, b"\x03\x47"), (52, b"\x01\x48"), (14, b"\x76\x00\x00"), (24, b"\x75"), (26, b"\x3c\x01\x00\x7f")):
        with check(nrios.DeviceStatus, "invalid request"):
            request(operation, payload)
    assert request(13)[4] == 0
    # The ESP QEMU models do not expose an external target on I2C0.
    for operation, payload in requests:
        with check(nrios.DeviceStatus, "I²C transaction timed out|I²C device did not acknowledge"):
            request(operation, payload)
    assert request(13)[4] == 1


def check_spi_module(request, model, *, signed=False):
    check = TestCase().assertRaisesRegex
    pins = [6, 7, 0, 1] if model == "esp32c3" else [18, 19, 20, 21]
    assert request(21) == bytes([*pins, 32]) + (500_000).to_bytes(4, "little")
    if signed:
        with check(nrios.DeviceStatus, "signed deployment"):
            request(22, b"\x00\x9f")
        return
    for mode in range(4):
        # The GPIO pins have no external SPI device in these fixtures.
        assert request(22, bytes([mode]) + bytes(range(32))) == bytes(32)
    for invalid in (b"\x00", b"\x04\xff", b"\x00" + bytes(33)):
        with check(nrios.DeviceStatus, "invalid request"):
            request(22, invalid)


def check_analog_modules(request, model, *, signed=False):
    check = TestCase().assertRaisesRegex
    pwm, adc = (10, 3) if model == "esp32c3" else (22, 0)
    idle = bytes([pwm, 0xe8, 3, 0, 0])
    assert request(15) == idle
    assert request(17) == bytes([adc, 12, 2])
    if signed:
        with check(nrios.DeviceStatus, "signed deployment"):
            request(16, b"\x80")
        assert request(15) == idle
    else:
        if model == "esp32c3":
            request(7, bytes([adc, 1, 0, 0]))
            with check(nrios.DeviceStatus, "GPIO is unavailable"):
                request(18)
            request(7, bytes([adc, 0, 0, 0]))
            request(7, bytes([pwm, 2, 0, 0]))
            with check(nrios.DeviceStatus, "GPIO is unavailable"):
                request(16, b"\x80")
            request(7, bytes([pwm, 0, 0, 0]))
        for duty in (0, 1, 128, 255):
            state = bytes([pwm, 0xe8, 3, duty, 1])
            assert request(16, bytes([duty])) == state
            assert request(15) == state
        if model == "esp32c3":
            request(7, bytes([pwm, 2, 1, 0]))
            assert request(15) == idle
            assert request(8, bytes([pwm, 0]))[-1] == 0
            request(7, bytes([pwm, 0, 0, 0]))
    # Neither QEMU target models ADC1 conversion completion.
    for _ in range(2):
        with check(nrios.DeviceStatus, "ADC conversion failed"):
            request(18)


def test(qemu, image, model="esp32c3", packages=APPS, *, stack_probe=None):
    with tempfile.TemporaryDirectory(prefix="qemu-lifecycle-", dir=ROOT / "build") as directory:
        flash = Path(directory) / "flash.bin"
        shutil.copyfile(image, flash)
        with boot(qemu, flash, model, stack_probe=stack_probe) as port:
            assert listed(port) == {}
            other_arch = flash.with_name("wrong-architecture.nra")
            body = bytearray((packages / "counter.nra").read_bytes())
            struct.pack_into("<H", body, 4, 5 if model == "esp32c3" else 1)
            body[44:48] = nrios.crc(body[:44])
            other_arch.write_bytes(body)
            failure = cli(port, "install", other_arch, check=False)
            assert failure.returncode != 0 and "connected device" in failure.stderr, failure.stderr
            assert listed(port) == {}
            counter = cli(port, "install", packages / "counter.nra")
            signal = cli(port, "install", packages / "signal.nra")
            assert listed(port) == {1: counter, 2: signal}
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                def request(op, data=b""):
                    return nrios.transact(fd, op, data, endpoint.timeout)

                check_ecm(request, model)
                check_i2c_modules(request, model)
                check_analog_modules(request, model)
            check_run(port, 1, 101, 102)
            check_run(port, 2, 202, 203)
        with boot(qemu, flash, model, stack_probe=stack_probe) as port:
            assert listed(port) == {1: counter, 2: signal}
            check_run(port, 1, 101, 102)
            update = cli(port, "install", packages / "counter-v2.nra")
            assert update["id"] == 1 and update["version"] == 2
            assert listed(port) == {1: update, 2: signal}
            check_run(port, 1, 301, 302)
            check_run(port, 2, 202, 203)
            assert cli(port, "remove", 1) == {"removed": 1}
            assert listed(port) == {2: signal}
            missing = cli(port, "run", 1, check=False)
            assert missing.returncode == 1 and "application not found" in missing.stderr
        with boot(qemu, flash, model, stack_probe=stack_probe) as port:
            assert listed(port) == {2: signal}
            check_run(port, 2, 202, 203)
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                def request(op, data=b""):
                    return nrios.transact(fd, op, data, endpoint.timeout)

                assert request(28) == b""
                arch = 1 if model == "esp32c3" else 5
                code = b"\x01\x00\x00\x00"  # c.nop, illegal instruction
                request(3, native_package(code, arch, 1, 1))
                with TestCase().assertRaisesRegex(nrios.DeviceStatus, "faulted or exceeded"):
                    request(5, struct.pack("<I", 1))
                app_id, kind, pc = struct.unpack("<IBI", request(20))
                assert (app_id, kind) == (1, 4) and pc % 2 == 0
                assert request(28) == struct.pack("<II", 1, 1) + nrios.crc(code) + b"\x02\0"
                request(4, struct.pack("<I", 1))
            assert cli(port, "fault") == {"app_id": 1, "kind": "riscv_trap", "pc": pc}
        with boot(qemu, flash, model, instruction_timing=True, stack_probe=stack_probe) as port:
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            with nrios.connection(endpoint) as fd:
                check_spi_module(lambda op, data=b"": nrios.transact(fd, op, data, endpoint.timeout), model)
        if stack_probe is None:
            check_efuse_fixture(qemu, flash, model)
    print("PASS: UART lifecycle, restart persistence, module commands, and read-only ECM")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--apps", type=Path, default=APPS)
    args = parser.parse_args()
    test(args.qemu, args.image, args.model, args.apps)
