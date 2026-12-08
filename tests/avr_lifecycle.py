#!/usr/bin/env python3
"""Exercise AVR native execution, flash, GPIO and peripherals in simavr."""

from argparse import ArgumentParser
from contextlib import contextmanager
import json
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unittest
from types import SimpleNamespace

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import nrios

BUILD = ROOT / "build/avr"


@contextmanager
def boot(saved, model, *, for_cli=False, stack_reports=None, high_fuse=None, lock_bits=None):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    command = [BUILD / "sim-nrios", BUILD / model / "nrios-sim.hex", saved, str(port), model]
    if stack_reports is not None:
        symbols = {}
        output = subprocess.check_output([
            os.environ.get("AVR_NM", "avr-nm"), "-S", BUILD / model / "nrios-sim.elf",
        ], text=True)
        for line in output.splitlines():
            fields = line.split()
            if fields and fields[-1] in ("app_stacks", "_end"):
                symbols[fields[-1]] = tuple(int(field, 16) for field in fields[:-2])
        base, length = symbols["app_stacks"]
        end, = symbols["_end"]
        assert base >= 0x800000 and end >= 0x800000 and length % 2 == 0
        command.extend(f"{value:x}" for value in (base - 0x800000, length // 2, end - 0x800000))
    with tempfile.TemporaryFile() as logs:
        env = os.environ.copy()
        if high_fuse is not None:
            env["NRIOS_SIM_AVR_FUSE_HIGH"] = f"{high_fuse:02x}"
        if lock_bits is not None:
            env["NRIOS_SIM_AVR_LOCK_BITS"] = f"{lock_bits:02x}"
        sim = subprocess.Popen(command, stdout=logs, stderr=logs, env=env)
        try:
            time.sleep(0.10)
            endpoint = SimpleNamespace(port=None, emulator_port=port, timeout=3.0)
            if for_cli:
                yield endpoint
            else:
                with nrios.connection(endpoint) as fd:
                    yield lambda op, body=b"": nrios.transact(fd, op, body, endpoint.timeout)
            assert sim.wait(timeout=4) == 0
            if stack_reports is not None:
                logs.seek(0)
                line, = [line for line in logs.read().decode().splitlines() if line.startswith("AVR stack ")]
                kernel, first, second, capacity, invalid = map(int, line.split()[2:])
                assert invalid == 0, (model, line)
                assert kernel <= capacity and max(first, second) < length // 2, (model, line)
                stack_reports.append((kernel, first, second, capacity))
        except BaseException:
            logs.seek(0)
            print(logs.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            if sim.poll() is None:
                sim.terminate()
                sim.wait(timeout=4)


def check_run(request, app_id, event):
    data = request(5, struct.pack("<I", app_id))
    assert struct.unpack("<iBI", data) == (event + 1, 1, event), data


def check_bme280(request):
    assert_error = unittest.TestCase().assertRaisesRegex
    expected = (2508, 100653, 47515)

    def sample(address=0x76):
        return struct.unpack("<iII", request(24, bytes([address])))

    def set_registers(reg, *values, address=0x76):
        assert request(14, bytes([address, len(values) + 1, 0, reg, *values])) == b""

    assert request(23) == b"\x76\x77"
    with assert_error(ValueError, "invalid request"):
        sample(0x50)
    with assert_error(ValueError, "BME280 chip ID"):
        sample(0x77)
    assert sample() == expected
    set_registers(0xd0, 0x60, address=0x77)
    assert sample(0x77) == expected
    set_registers(0xf3, 1)  # Simulate calibration still copying from NVM.
    with assert_error(ValueError, "measurement timed out"):
        sample()
    set_registers(0xf3, 0)
    for divisor in (0, 1):
        set_registers(0x8e, divisor, 0)
        with assert_error(ValueError, "invalid BME280 calibration or sample"):
            sample()
    set_registers(0x8e, 0x7d, 0x8e)
    set_registers(0xfd, 0x80, 0)  # Sensor's disabled-channel marker.
    with assert_error(ValueError, "invalid BME280 calibration or sample"):
        sample()
    set_registers(0xfd, 0, 0)
    assert sample() == (*expected[:2], 0)
    set_registers(0xfd, 0xff, 0xff)
    assert sample() == (*expected[:2], 100000)
    set_registers(0xfd, 0x75, 0x30)
    assert sample() == expected


def check_ssd1306(request):
    assert_error = unittest.TestCase().assertRaisesRegex
    glyph_a = bytes.fromhex("7c 7e 13 13 7e 7c 00 00")
    glyph_b = bytes.fromhex("41 7f 7f 49 49 7f 36 00")
    glyph_tilde = bytes.fromhex("02 03 01 03 02 03 01 00")
    title_n = bytes.fromhex("80 80 f9 f3 e7 80 80 ff")

    def monitor_write(register, value):
        assert request(14, bytes([0x3e, 2, 0, register, value])) == b""

    def monitor_read(register, count=1):
        return request(14, bytes([0x3e, 1, count, register]))

    assert request(25) == bytes([0x3c, 0x3d, 128, 64, 16])
    for bad in (b"", b"\x3e\x00\x00", b"\x3c\x01\x00", b"\x3c\x01\x00\x1f",
                b"\x3c\x11\x00" + b"A" * 17):
        with assert_error(ValueError, "invalid request"):
            request(26, bad)

    header = b"\x3c\x01\x01AB"
    assert request(26, header) == b""
    assert monitor_read(0xfb) == b"\1"
    assert monitor_read(0, 8) == b"\xff" * 8
    assert monitor_read(44, 8) == title_n
    monitor_write(0xfd, 2)
    assert monitor_read(60, 8) == glyph_a
    assert monitor_read(68, 8) == bytes(8)
    monitor_write(0xfd, 4)
    assert monitor_read(60, 8) == glyph_b

    monitor_write(0xff, 1)
    with assert_error(ValueError, "did not acknowledge"):
        request(26, b"\x3d\x00\x00")
    monitor_write(0xff, 3)
    assert request(26, b"\x3d\x00\x00") == b""
    monitor_write(0xfc, 1)
    assert monitor_read(0xfb) == b"\1"
    assert monitor_read(60, 8) == bytes(8)
    monitor_write(0xfc, 0)
    assert monitor_read(60, 8) == glyph_b

    monitor_write(0xfe, 1)
    with assert_error(ValueError, "SSD1306 update timed out"):
        request(26, header)
    assert monitor_read(0xfb) == b"\0"  # Partial frame stays off.
    monitor_write(0xfe, 0)
    assert request(26, b"\x3c\x10\x10" + b"A" * 16 + b"~" * 16) == b""
    assert monitor_read(0xfb) == b"\1"
    assert monitor_read(120, 8) == glyph_tilde
    monitor_write(0xfd, 2)
    assert monitor_read(0, 8) == glyph_a
    assert monitor_read(120, 8) == glyph_a
    assert request(13)[-1] == 0


def task_package(directory, model, architecture, name, app_id, source, defines=(), *, stack=128):
    elf = directory / f"{name}.elf"
    package = directory / f"{name}.nra"
    subprocess.run([
        os.environ.get("AVR_GCC", "avr-gcc"), f"-mmcu={model}", "-Os", "-mrelax",
        "-ffreestanding", "-ffunction-sections", "-nostdlib", "-Isdk", *defines,
        "-Wl,--gc-sections,-T,ports/avr/app.ld", source, "-o", elf,
    ], check=True, cwd=ROOT)
    subprocess.run([
        sys.executable, ROOT / "ports/avr/package.py", elf, package,
        "--id", str(app_id), "--version", "3", "--name", name, "--arch", str(architecture),
        "--stack", str(stack),
    ], check=True, cwd=ROOT)
    return package.read_bytes()


def snapshot(data):
    count, isolated = data[:2]
    assert isolated == 0 and len(data) == 2 + count * 28
    fields = struct.Struct("<IBiIIIHBI")
    return {entry[0]: entry[1:] for entry in fields.iter_unpack(data[2:])}


def poll_tasks(request, ready, *, across_reset=False):
    deadline = time.monotonic() + 20
    while True:
        try:
            tasks = snapshot(request(9))
        except TimeoutError:
            if not across_reset or time.monotonic() >= deadline:
                raise
            continue
        if ready(tasks):
            return tasks
        assert time.monotonic() < deadline, tasks
        time.sleep(0.01)


def check_scheduler(directory, model, architecture, spin, regular, stack_reports):
    probe = directory / "probe.c"
    probe.write_text("""#include "nrios_app.h"
int32_t nrios_app_main(nrios_emit_fn emit, void *context) {
    volatile uint8_t sample[224];
    for (uint8_t index = 0; index < sizeof(sample); ++index) sample[index] = index;
    for (uint32_t count = 1; count <= 128; ++count) {
        for (volatile uint16_t delay = 0; delay < 400; ++delay) {}
        if (sample[count] != count || emit(context, count)) return -1;
    }
    return 321;
}
""")
    second = task_package(directory, model, architecture, "Probe", 2, probe, stack=256)
    spinner2 = task_package(directory, model, architecture, "Spin-two", 2, "examples/task.c", ("-DTASK_SPIN",))
    a, b = struct.pack("<I", 1), struct.pack("<I", 2)
    assert_error = unittest.TestCase().assertRaisesRegex
    with boot(directory / "scheduler.bin", model, stack_reports=stack_reports) as request:
        assert request(12) == b"\0\0"
        assert snapshot(request(9)) == {}
        request(3, spin)
        request(3, second)
        assert snapshot(request(10, a))[1][0] == 1
        assert snapshot(request(10, b))[2][0] == 1
        for op, payload in [(3, spin), (4, a), (5, a), (10, a)]:
            with assert_error(ValueError, "application is running"):
                request(op, payload)

        finished = poll_tasks(request, lambda tasks: tasks[2][0] != 1)
        assert finished[1][0] == 1 and finished[1][5] > 0, finished
        state, exit_code, cause, _, _, slices, has_event, value = finished[2]
        assert (state, exit_code, cause, has_event, value) == (2, 321, 0, 1, 128), finished
        assert slices > 1

        request(3, spinner2)
        request(10, b)
        both = poll_tasks(request, lambda tasks: all(task[5] > 0 for task in tasks.values()))
        assert all(task[0] == 1 and task[6:] == (1, 606) for task in both.values()), both
        assert request(14, bytes([0x54, 1, 2, 0x28])) == b"\x28\x29"
        assert request(22, b"\0\x10") == b"\xb5"
        assert request(26, b"\x3c\x01\x00A") == b""
        expired = poll_tasks(request, lambda tasks: tasks[1][0] != 1)
        state, _, cause, pc, address, slices, _, _ = expired[1]
        assert (state, cause, address, slices) == (5, 2, 0, 15625), expired
        assert 0x6000 <= pc < 0x6800 and pc % 2 == 0, hex(pc)
        assert expired[2][0] == 1, expired

        progressed = poll_tasks(request, lambda tasks: tasks[2][5] > expired[2][5])
        assert progressed[2][0] == 1, progressed
        assert snapshot(request(11, b))[2][0] == 4
        request(3, regular)
        check_run(request, 2, 202)
        assert request(20) == b""  # Background expiry stays in task diagnostics.
    if stack_reports is not None:
        _, first, second, _ = stack_reports[-1]
        assert first >= 35 and second >= 224 + 35, (model, first, second)


def check_watchdog(directory, model, architecture, regular, stack_reports):
    source = directory / "irq-off.c"
    source.write_text("""#include "nrios_app.h"
int32_t nrios_app_main(nrios_emit_fn emit, void *context) {
    (void)emit;
    (void)context;
    __asm__ volatile ("cli");
    for (;;) __asm__ volatile ("nop");
}
""")
    hung = task_package(directory, model, architecture, "IRQs off", 1, source)
    peer = task_package(directory, model, architecture, "Peer", 2, "examples/task.c", ("-DTASK_SPIN",))
    a, b = struct.pack("<I", 1), struct.pack("<I", 2)
    saved = directory / "watchdog.bin"
    recovered = struct.pack("<IBI", 1, 3, 0)
    assert_error = unittest.TestCase().assertRaisesRegex
    with boot(saved, model, stack_reports=stack_reports) as request:
        installed = request(3, hung)
        installed_peer = request(3, peer)
        request(7, bytes([7, 2, 1, 0]))
        for _ in range(2):
            with assert_error(ValueError, "exceeded its budget"):
                request(5, a)
            assert request(20) == recovered
            assert request(2) == b"\2" + installed + installed_peer
            assert request(6)[-10:-5] == bytes([7, 2, 1, 0, 1])
        assert snapshot(request(10, b))[2][0] == 1
        assert snapshot(request(10, a))[1][0] == 1
        # A query sent before the watchdog fires can be lost when UART resets.
        poll_tasks(request, lambda tasks: not tasks, across_reset=True)
        assert request(20) == recovered
        assert request(2) == b"\2" + installed + installed_peer
        request(3, regular)
        check_run(request, 2, 202)
        assert request(20) == recovered
        assert request(14, bytes([0x54, 1, 2, 0x28])) == b"\x28\x29"
    with boot(saved, model) as request:
        assert request(20) == b""
        check_run(request, 2, 202)
    # BOOTRST=0 selects one of four byte addresses. BOOTRST=1 always
    # enters the application vector directly, irrespective of BOOTSZ.
    enabled_boot_fuses = [0xd8 | (size << 1) for size in range(4)]
    for high_fuse in [*enabled_boot_fuses, 0xdf]:
        with boot(saved, model, high_fuse=high_fuse) as request:
            assert request(20) == b""
            assert bool(request(27)[4] & 0x80) == (high_fuse & 1 == 0)
            check_run(request, 2, 202)
            with assert_error(ValueError, "exceeded its budget"):
                request(5, a)
            assert request(20) == recovered
            check_run(request, 2, 202)


def check_flash_lock(directory, model, flash_size):
    saved = directory / "flash-lock.bin"
    artifacts = BUILD / model
    app = (artifacts / "app-101.nra").read_bytes()
    update = (artifacts / "app-301.nra").read_bytes()
    another = (artifacts / "app-202.nra").read_bytes()
    app_id = struct.pack("<I", 1)
    assert_error = unittest.TestCase().assertRaisesRegex
    with boot(saved, model) as request:
        installed = request(3, app)
        check_run(request, 1, 101)
    original_flash = saved.read_bytes()[:flash_size]

    with boot(saved, model, lock_bits=0xfb) as request:
        assert struct.unpack("<BBHHBB", request(27))[3] & (1 << 12)
        for operation, payload in ((3, update), (3, another), (4, app_id)):
            with assert_error(nrios.DeviceStatus, "BLB01 locks application flash writes") as failure:
                request(operation, payload)
            assert failure.exception.status == 27
        assert request(2) == b"\1" + installed
        check_run(request, 1, 101)
        assert request(7, bytes([7, 2, 1, 0]))[1:6] == bytes([7, 2, 1, 0, 1])
    assert saved.read_bytes()[:flash_size] == original_flash

    with boot(saved, model, for_cli=True, lock_bits=0xfb) as endpoint:
        result = subprocess.run(
            [sys.executable, ROOT / "tools/nrios.py", "install", "--emulator-port",
             str(endpoint.emulator_port), artifacts / "app-301.nra"],
            capture_output=True, text=True,
        )
        assert result.returncode != 0 and "BLB01 locks application flash writes" in result.stderr, result
    assert saved.read_bytes()[:flash_size] == original_flash


def test(model, measure_stack=False):
    directory_path = BUILD / model
    expected = {"atmega328p": (2, 1, 2, 384, 256, 32768, 2048, 2048),
                "atmega2560": (3, 1, 2, 384, 256, 262144, 8192, 4096)}[model]
    nano = model == "atmega328p"
    spi_pins = (13, 11, 12, 10) if nano else (52, 51, 50, 53)
    i2c_pins = (18, 19) if nano else (20, 21)
    ecm_source, ecm_set = (5, 0x4180) if nano else (6, 0xa700)
    assert_error = unittest.TestCase().assertRaisesRegex
    a = struct.pack("<I", 1)
    stack_reports = [] if measure_stack else None
    with tempfile.TemporaryDirectory(prefix="avr-lifecycle-", dir=BUILD) as directory:
        directory = Path(directory)
        saved = directory / "flash.bin"
        spin = task_package(directory, model, expected[0], "Spin", 1, "examples/task.c", ("-DTASK_SPIN",))
        with boot(saved, model, stack_reports=stack_reports) as request:
            assert nrios.INFO.unpack(request(1)) == expected
            assert request(12) == b"\0\0"
            assert request(27) == struct.pack("<BBHHBB", 1, ecm_source, 0xff80, ecm_set, 0, 0)
            with assert_error(ValueError, "invalid request"):
                request(27, b"\x00")
            assert request(6) == bytes([2, 7, 0, 0, 0, 0, 13, 0, 0, 0, 0])
            assert struct.unpack("<5BI", request(21)) == (*spi_pins, 32, 1_000_000)
            for message in (b"", b"\0", b"\4\x10", bytes(34)):
                with assert_error(ValueError, "invalid request"):
                    request(22, message)
            tx = bytes(range(32))
            for mode in range(4):
                assert request(22, bytes([mode]) + tx) == bytes(byte ^ 0xa5 ^ mode for byte in tx)
            with assert_error(ValueError, "SPI bus error"):
                request(22, b"\0\xee")
            with assert_error(ValueError, "SPI transaction timed out"):
                request(22, b"\0\xef")
            assert request(22, b"\0\x10") == b"\xb5"
            assert request(13) == bytes([*i2c_pins, 16, 16, 0])
            for bad in [bytes([0, 0, 1]), bytes([0x50, 0, 0]), bytes([0x50, 0, 17]),
                        bytes([0x50, 2, 0, 1]), bytes([0x78, 0, 1])]:
                with assert_error(ValueError, "invalid request"):
                    request(14, bad)
            assert request(14, bytes([0x54, 1, 2, 0x28])) == b"\x28\x29"
            assert request(14, bytes([0x50, 1, 16, 0x10])) == bytes(range(0x10, 0x20))
            assert request(14, bytes([0x50, 3, 0, 0x24, 0xad, 0xe2])) == b""
            assert request(14, bytes([0x50, 1, 0, 0x24])) == b""
            assert request(14, bytes([0x50, 0, 2])) == b"\xad\xe2"
            for address, payload, error in [
                (0x53, bytes([0, 1]), "did not acknowledge"),
                (0x55, bytes([1, 0, 0x24]), "did not acknowledge"),
                (0x52, bytes([1, 0, 0x24]), "bus error"),
                (0x51, bytes([1, 0, 0x24]), "timed out"),
            ]:
                with assert_error(ValueError, error):
                    request(14, bytes([address]) + payload)
                assert request(14, bytes([0x50, 1, 2, 0x24])) == b"\xad\xe2"
            assert request(13)[-1] == 0
            check_bme280(request)
            check_ssd1306(request)
            assert request(6) == bytes([2, 7, 0, 0, 0, 0, 13, 0, 0, 0, 0])
            assert request(7, bytes([13, 2, 1, 0]))[-5:] == bytes([13, 2, 1, 0, 1])
            assert request(8, bytes([13, 0]))[-5:] == bytes([13, 2, 1, 0, 0])
            if nano:
                with assert_error(ValueError, "SPI controller or pins are already in use"):
                    request(22, b"\0\x10")
            else:
                assert request(22, b"\0\x10") == b"\xb5"
            assert request(6)[-5:] == bytes([13, 2, 1, 0, 0])
            pwm_pin, adc_pin = (3, 14) if model == "atmega328p" else (9, 54)
            assert request(15) == struct.pack("<BHBB", pwm_pin, 977, 0, 0)
            assert request(16, bytes([128])) == struct.pack("<BHBB", pwm_pin, 977, 128, 1)
            assert request(17) == bytes([adc_pin, 10, 1])
            measured, = struct.unpack("<H", request(18))
            assert 500 <= measured <= 524, measured
            assert request(2) == b"\0"
            app_a = request(3, (directory_path / "app-101.nra").read_bytes())
            app_b = request(3, (directory_path / "app-202.nra").read_bytes())
            check_run(request, 1, 101)
            check_run(request, 2, 202)
            assert request(2) == b"\2" + app_a + app_b
        with boot(saved, model, stack_reports=stack_reports) as request:
            assert request(2) == b"\2" + app_a + app_b
            assert request(6)[-5:] == bytes([13, 2, 1, 0, 1])
            if nano:
                with assert_error(ValueError, "SPI controller or pins are already in use"):
                    request(22, b"\0\x10")
                assert request(7, bytes([13, 0, 0, 0]))[-5:] == bytes([13, 0, 0, 0, 0])
                assert request(22, b"\0\x10") == b"\xb5"
                request(7, bytes([13, 2, 1, 0]))
            updated = request(3, (directory_path / "app-301.nra").read_bytes())
            check_run(request, 1, 301)
            check_run(request, 2, 202)
            assert request(2) == b"\2" + updated + app_b
            request(4, a)
            assert request(2) == b"\1" + app_b
        with boot(saved, model, stack_reports=stack_reports) as request:
            assert request(2) == b"\1" + app_b
            check_run(request, 2, 202)
            assert request(20) == b""
            try:
                request(5, a)
            except ValueError as error:
                assert "application not found" in str(error)
            else:
                raise AssertionError("deleted app was runnable")
            installed = request(3, spin)
            for attempt in range(12):
                with assert_error(ValueError, "exceeded its budget"):
                    request(5, a)
                app_id, kind, pc = struct.unpack("<IBI", request(20))
                # The previously deleted slot alternates banks. The captured
                # byte PC must land inside its installed native code.
                page_size = 128 if nano else 256
                possible_entries = (0x6000 + page_size, 0x6000 + 5 * page_size)
                assert (app_id, kind) == (1, 2), (attempt, app_id, kind, pc)
                assert any(entry <= pc < entry + len(spin) - 48 for entry in possible_entries), hex(pc)
                check_run(request, 2, 202)
                assert struct.unpack("<IBI", request(20)) == (app_id, kind, pc)
            assert request(2) == b"\2" + installed + app_b
            assert request(14, bytes([0x54, 1, 2, 0x28])) == b"\x28\x29"
            if nano:
                with assert_error(ValueError, "SPI controller or pins are already in use"):
                    request(22, b"\0\x10")
                request(7, bytes([13, 0, 0, 0]))
            assert request(22, b"\0\x10") == b"\xb5"
        with boot(saved, model) as request:
            assert request(20) == b""
            assert request(2) == b"\2" + installed + app_b
            check_run(request, 2, 202)
            request(4, a)
        regular = (directory_path / "app-202.nra").read_bytes()
        check_scheduler(directory, model, expected[0], spin, regular, stack_reports)
        check_watchdog(directory, model, expected[0], regular, stack_reports)
        check_flash_lock(directory, model, expected[5])
        cli_state = directory / "cli.bin"
        sck, mosi, miso, cs = spi_pins
        for command, args, expected in [
            ("spi-info", [], {"sck": sck, "mosi": mosi, "miso": miso, "cs": cs,
                              "max_bytes": 32, "clock_hz": 1_000_000}),
            ("spi-transfer", ["10 ab", "--mode", "2"], {"read": "b7 0c"}),
            ("i2c-info", [], {"sda": i2c_pins[0], "scl": i2c_pins[1],
                              "write_limit": 16, "read_limit": 16, "active": False}),
            ("i2c-transfer", ["0x50", "--write", "10", "--read", "2"], {"read": "10 11"}),
            ("bme280-info", [], {"addresses": ["0x76", "0x77"]}),
            ("bme280-sample", ["0x76"], {"temperature_c": 25.08, "pressure_pa": 100653,
                                      "humidity_percent": 47.515}),
            ("ssd1306-info", [], {"addresses": ["0x3c", "0x3d"], "width": 128, "height": 64,
                                "max_text": 16}),
            ("ssd1306-show", ["0x3c", "Ready", "NriOS"], {"updated": "0x3c"}),
            ("ecm-report", [], {
                "application_policy": {"signed_application_policy": False, "hardware_unprivileged_mode": False},
                "hardware": {
                    "source": f"avr_{model}_emulator", "boot_mode": None, "chained_boot": None,
                    "bootrst": nano, "spien": True, ("dwen" if nano else "jtagen"): not nano,
                    "lb1": not nano, "lb2": False, "blb01": False, "blb02": not nano,
                    "blb11": nano, "blb12": not nano,
                },
            }),
        ]:
            with boot(cli_state, model, for_cli=True) as endpoint:
                data = subprocess.check_output(
                    [sys.executable, ROOT / "tools/nrios.py", command,
                     "--emulator-port", str(endpoint.emulator_port), *args],
                    text=True,
                )
                assert json.loads(data) == expected
    print(f"{model}: all reset entries, native lifecycle, scheduling, recovery, flash lock, persistent flash/GPIO, SPI, I²C, BME280 and SSD1306 passed")
    if stack_reports is not None:
        kernel, first, second, capacity = map(max, zip(*stack_reports))
        print(f"{model}: peak stack bytes: kernel {kernel}/{capacity}, app slot 1 {first}, app slot 2 {second}")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=["atmega328p", "atmega2560"], action="append")
    parser.add_argument("--measure-stack", action="store_true", help="measure peak stack depth in simavr")
    args = parser.parse_args()
    for model in args.model or ["atmega328p", "atmega2560"]:
        test(model, args.measure_stack)
