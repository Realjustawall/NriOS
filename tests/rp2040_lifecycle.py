#!/usr/bin/env python3
"""Exercise the RP2040 Cortex-M0+ firmware over emulated UART0."""

from argparse import ArgumentParser
from contextlib import contextmanager
import json
import os
from pathlib import Path
import select
import struct
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest

from stm32_lifecycle import ROOT, check_recovery, check_run, check_scheduler, nrios, package

BUILD = ROOT / "build/rp2040"


@contextmanager
def boot(args):
    with tempfile.TemporaryFile() as logs, subprocess.Popen(
        [args.node, ROOT / "tests/rp2040_uart.mjs", Path(args.emulator).resolve().as_uri(),
         BUILD / getattr(args, "image", "nrios-sim.bin"), Path(args.bootrom).resolve()],
        stdout=subprocess.PIPE, stderr=logs,
    ) as simulator:
        try:
            if not select.select([simulator.stdout], [], [], 5)[0]:
                raise RuntimeError("RP2040 UART bridge did not start")
            port = int(simulator.stdout.readline())
            yield SimpleNamespace(port=None, emulator_port=port, timeout=5.0)
        except BaseException:
            logs.seek(0)
            print(logs.read().decode(errors="replace")[-2000:])
            raise
        finally:
            simulator.terminate()
            simulator.wait(timeout=5)


def test(args):
    with tempfile.TemporaryDirectory(prefix="pico-", dir=BUILD) as directory:
        path = Path(directory)
        target = dict(arch=6, cpu="cortex-m0plus", port="rp2040")
        a = package(path, 1, 1, 101, **target)
        b = package(path, 2, 1, 202, **target)
        update = package(path, 1, 2, 301, **target)
        foreign = package(path, 3, 1, 401)
    assertions = unittest.TestCase()
    with boot(args) as endpoint, nrios.connection(endpoint) as fd:
        def request(operation, payload=b""):
            return nrios.transact(fd, operation, payload, endpoint.timeout)

        assert nrios.INFO.unpack(request(1)) == (6, 1, 2, 2048, 2048, 2097152, 270336, 0)
        with assertions.assertRaisesRegex(ValueError, "incompatible architecture"):
            request(3, foreign)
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
        check_recovery(request, 6, 2, 202)

        assert request(6) == bytes([2, 15, 0, 0, 0, 0, 25, 0, 0, 0, 0])
        assert request(7, bytes([15, 2, 1, 0]))[1:6] == bytes([15, 2, 1, 0, 1])
        assert request(8, bytes([15, 0]))[1:6] == bytes([15, 2, 1, 0, 0])
        with assertions.assertRaisesRegex(ValueError, "GPIO is unavailable"):
            request(7, bytes([0, 2, 1, 0]))
        assert struct.unpack("<BHBB", request(15)) == (16, 1000, 0, 0)
        assert struct.unpack("<BHBB", request(16, bytes([128]))) == (16, 1000, 128, 1)
        assert request(17) == bytes([26, 12, 2])
        assert struct.unpack("<H", request(18)) == (1234,)

        assert request(13) == bytes([4, 5, 16, 16, 0])
        for invalid in [bytes([0, 0, 1]), bytes([0x50, 0, 0]), bytes([0x50, 0, 17]),
                        bytes([0x50, 2, 0, 0x10])]:
            with assertions.assertRaisesRegex(ValueError, "invalid request"):
                request(14, invalid)
        assert request(13)[-1] == 0
        assert request(14, bytes([0x50, 1, 16, 0x10])) == bytes(range(0x10, 0x20))
        assert request(13)[-1] == 1
        assert request(14, bytes([0x50, 3, 0, 0x24, 0xAD, 0xE2])) == b""
        assert request(14, bytes([0x50, 1, 0, 0x24])) == b""
        assert request(14, bytes([0x50, 0, 2])) == bytes([0xAD, 0xE2])
        for address, error in [(0x53, "did not acknowledge"), (0x52, "bus error"),
                               (0x51, "timed out")]:
            with assertions.assertRaisesRegex(ValueError, error):
                request(14, bytes([address, 1, 0, 0x10]))
            assert request(13)[-1] == 0
            assert request(14, bytes([0x50, 1, 2, 0x24])) == bytes([0xAD, 0xE2])
        check_run(request, 2, 202)

        assert struct.unpack("<5BI", request(21)) == (10, 11, 8, 9, 32, 992063)
        for invalid in [b"", b"\x00", b"\x04\xff", bytes(34)]:
            with assertions.assertRaisesRegex(ValueError, "invalid request"):
                request(22, invalid)
        tx = bytes(range(32))
        for mode in range(4):
            assert request(22, bytes([mode]) + tx) == bytes(byte ^ 0xA5 ^ mode for byte in tx)
        with assertions.assertRaisesRegex(ValueError, "SPI transaction timed out"):
            request(22, b"\x00\xee")
        assert request(22, b"\x00\x10") == bytes([0xB5])

        assert request(23) == bytes([0x76, 0x77])
        with assertions.assertRaisesRegex(ValueError, "invalid request"):
            request(24, b"\x50")
        with assertions.assertRaisesRegex(ValueError, "BME280 chip ID"):
            request(24, b"\x77")

        def sample(address=0x76):
            values = struct.unpack("<iII", request(24, bytes([address])))
            assert values[0] == 2508 and abs(values[1] - 100653) <= 1, values
            assert abs(values[2] - 47518) <= 20, values

        sample()
        request(14, bytes([0x77, 2, 0, 0xd0, 0x60]))
        sample(0x77)
        request(14, bytes([0x76, 2, 0, 0xf3, 0x01]))
        with assertions.assertRaisesRegex(ValueError, "measurement timed out"):
            request(24, b"\x76")
        request(14, bytes([0x76, 2, 0, 0xf3, 0x00]))
        sample()
        request(14, bytes([0x76, 3, 0, 0x8e, 0, 0]))
        with assertions.assertRaisesRegex(ValueError, "invalid BME280 calibration"):
            request(24, b"\x76")
        check_run(request, 2, 202)


        assert request(25) == bytes([0x3c, 0x3d, 128, 64, 16])
        for invalid in [bytes([0x3e, 0, 0]), bytes([0x3c, 1, 0]), bytes([0x3c, 1, 0, 9]),
                        bytes([0x3c, 17, 0]) + b"X" * 17]:
            with assertions.assertRaisesRegex(ValueError, "invalid request"):
                request(26, invalid)
        first = bytes([0x3c, 1, 1]) + b"AB"
        assert request(26, first) == b""
        pixel_a = bytes([0x7c, 0x7e, 0x13, 0x13, 0x7e, 0x7c, 0x00, 0x00])
        assert request(14, bytes([0x3e, 1, 8, 60])) == pixel_a
        assert request(14, bytes([0x3e, 1, 8, 188])) != bytes(8)
        with assertions.assertRaisesRegex(ValueError, "did not acknowledge"):
            request(26, bytes([0x3d, 0, 0]))
        assert request(26, bytes([0x3d, 0, 0])) == b""
        assert request(14, bytes([0x3e, 1, 8, 60])) == bytes(8)
        assert request(14, bytes([0x3e, 1, 8, 188])) == bytes(8)
        request(14, bytes([0x3e, 2, 0, 255, 1]))
        with assertions.assertRaisesRegex(ValueError, "SSD1306 update timed out"):
            request(26, first)
        assert request(14, bytes([0x3e, 1, 8, 60])) == bytes(8)
        request(14, bytes([0x3e, 2, 0, 255, 0]))
        assert request(26, first) == b""
        assert request(14, bytes([0x3e, 1, 8, 60])) == pixel_a
        assert request(26, bytes([0x3c, 16, 16]) + b"A" * 16 + b"~" * 16) == b""
        assert request(14, bytes([0x3e, 1, 8, 120])) == pixel_a
        assert request(14, bytes([0x3e, 1, 8, 248])) != bytes(8)
        check_run(request, 2, 202)

    with boot(args) as endpoint, nrios.connection(endpoint) as fd:
        assert nrios.transact(fd, 2, b"", endpoint.timeout) == b"\0"
        check_scheduler(lambda op, payload=b"": nrios.transact(fd, op, payload, endpoint.timeout), 6, b)
    print("RP2040: native Thumb lifecycle, HardFault entry, two-task scheduling, budget, GPIO latch, PWM commands, ADC sample, I2C and SPI transfer and recovery, BME280 sampling, and SSD1306 frame updates passed")

    for name, params, expected in [
        ("i2c-info", [], {"sda": 4, "scl": 5, "write_limit": 16, "read_limit": 16, "active": False}),
        ("i2c-transfer", ["0x50", "--write", "10", "--read", "2"], {"read": "10 11"}),
        ("spi-info", [], {"sck": 10, "mosi": 11, "miso": 8, "cs": 9,
                          "max_bytes": 32, "clock_hz": 992063}),
        ("spi-transfer", ["10 ab", "--mode", "2"], {"read": "b7 0c"}),
        ("bme280-info", [], {"addresses": ["0x76", "0x77"]}),
        ("bme280-sample", ["0x76"], {"temperature_c": 25.08, "pressure_pa": 100653,
                                     "humidity_percent": 47.515}),
        ("ssd1306-info", [], {"addresses": ["0x3c", "0x3d"], "width": 128, "height": 64,
                              "max_text": 16}),
        ("ssd1306-show", ["0x3c", "Ready", "NriOS"], {"updated": "0x3c"}),
        ("ecm-report", [], {"application_policy": {"signed_application_policy": False,
                                                  "hardware_unprivileged_mode": False},
                            "hardware": None}),
    ]:
        with boot(args) as endpoint:
            result = subprocess.check_output(
                [sys.executable, ROOT / "tools/nrios.py", name, "--emulator-port",
                 str(endpoint.emulator_port), *params],
                cwd=ROOT, text=True,
            )
            assert json.loads(result) == expected

    if args.studio:
        with boot(args) as endpoint:
            env = dict(os.environ, NRIOS_TEST_ARCH="6", NRIOS_TEST_PORT=str(endpoint.emulator_port))
            env.setdefault("CARGO_PROFILE_RELEASE_LTO", "thin")
            env.setdefault("CARGO_PROFILE_RELEASE_CODEGEN_UNITS", "8")
            subprocess.run(
                ["cargo", "test", "--locked", "--release", "-p", "nrios-studio",
                 "native_studio_secondary_target", "--", "--ignored", "--nocapture"],
                cwd=ROOT, env=env, check=True,
            )


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--node", default="node")
    parser.add_argument("--emulator", required=True, help="rp2040js ESM entry path")
    parser.add_argument("--bootrom", required=True, help="RP2040 B1 Boot ROM TypeScript word array")
    parser.add_argument("--studio", action="store_true", help="also test all Studio build templates")
    test(parser.parse_args())
