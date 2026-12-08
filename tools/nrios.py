#!/usr/bin/env python3
"""Build a native NriOS package or manage one local device session."""

import argparse
import contextlib
import json
import os
from pathlib import Path
import select
import socket
import struct
import sys
import time
import zlib

FLAG = 0x7E
ESC = 0x7D
PROTOCOL = 1
ARCH = 1
ABI = 1
MAX_CODE = 2048
MAX_PACKAGE = MAX_CODE + 48
MAX_INSTALL = MAX_PACKAGE + 68
MAX_REPLY = 65
HEADER = struct.Struct("<BBHH")
INFO = struct.Struct("<HHBHHIII")
METADATA = struct.Struct("<IIHHH16s")
OPS = {"info": 1, "list": 2, "install": 3, "remove": 4, "run": 5, "security": 12, "i2c-info": 13, "i2c-transfer": 14, "fault": 20, "spi-info": 21, "spi-transfer": 22, "bme280-info": 23, "bme280-sample": 24, "ssd1306-info": 25, "ssd1306-show": 26, "ecm-report": 27}
ERRORS = {
    1: "unsupported protocol version",
    2: "unknown operation",
    3: "invalid request or package",
    4: "incompatible architecture or ABI",
    5: "package integrity check failed",
    6: "storage unavailable, conflicting, or failed",
    7: "all application slots are occupied",
    8: "application not found",
    9: "flash generation counter exhausted",
    10: "GPIO is unavailable for this operation",
    11: "native task faulted or exceeded its budget",
    12: "application is running or task slots are occupied",
    13: "operation denied by signed deployment policy",
    14: "application version rollback or conflict",
    15: "I²C bus error",
    16: "I²C device did not acknowledge",
    17: "I²C transaction timed out",
    18: "required memory isolation is unavailable",
    19: "ADC conversion failed",
    20: "SPI transaction timed out",
    21: "BME280 chip ID does not match",
    22: "invalid BME280 calibration or sample",
    23: "BME280 measurement timed out",
    24: "SSD1306 update timed out",
    25: "SPI controller or pins are already in use",
    26: "SPI bus error",
    27: "AVR BLB01 locks application flash writes",
    28: "STM32 application flash is write-protected or its protection state is unknown",
}


class DeviceStatus(ValueError):
    def __init__(self, status):
        self.status = status
        super().__init__(ERRORS.get(status, f"device error {status}"))


def crc(data):
    return struct.pack("<I", zlib.crc32(data))


def native_image(path):
    elf = Path(path).read_bytes()
    elf_header = struct.Struct("<16sHHIIIIIHHHHHH")
    program_header = struct.Struct("<IIIIIIII")
    section_header = struct.Struct("<IIIIIIIIII")
    if len(elf) < elf_header.size:
        raise ValueError("truncated ELF header")
    ident, kind, machine, version, entry, phoff, shoff, flags, ehsize, phsize, phcount, shsize, shcount, _ = elf_header.unpack_from(elf)
    if (
        ident[:7] != b"\x7fELF\x01\x01\x01" or kind != 2 or machine != 243
        or version != 1 or flags & ~1 or ehsize != elf_header.size
        or phsize != program_header.size or phoff < ehsize or phoff + phcount * phsize > len(elf)
        or shcount == 0 or shsize != section_header.size or shoff + shcount * shsize > len(elf)
    ):
        raise ValueError("expected a static ELF32 little-endian RISC-V executable with the soft-float ABI")
    loads = []
    for index in range(phcount):
        segment = program_header.unpack_from(elf, phoff + index * phsize)
        if segment[0] == 1:
            loads.append(segment)
        elif segment[0] in (2, 3, 7):
            raise ValueError("dynamic linking and thread-local storage are unsupported")
    if len(loads) != 1:
        raise ValueError("expected one loadable code segment from sdk/rv32-app.ld")
    _, offset, virtual, physical, file_size, memory_size, permissions, _ = loads[0]
    if (
        virtual != 0 or physical != 0 or memory_size != file_size or permissions != 5
        or not 4 <= file_size <= MAX_CODE or offset + file_size > len(elf)
        or file_size % 4 or entry % 2 or entry + 2 > file_size
    ):
        raise ValueError("invalid code segment, length, or entry point")
    allocated = 0
    for index in range(shcount):
        _, section_type, section_flags, address, file_offset, size, *_ = section_header.unpack_from(elf, shoff + index * shsize)
        if not size:
            continue
        if section_type in (4, 9, 19):
            raise ValueError("ELF still contains relocations")
        if section_flags & 2:
            allocated += 1
            if (section_type, section_flags, address, file_offset, size) != (1, 6, 0, offset, file_size):
                raise ValueError("unexpected allocated ELF section")
    if allocated != 1:
        raise ValueError("expected a single executable section")
    return elf[offset:offset + file_size], entry


def pack(args):
    code, entry = native_image(args.elf)
    name = args.name.encode("ascii")
    if not 1 <= len(name) <= 16 or any(not 32 <= value <= 126 for value in name):
        raise ValueError("name must contain 1–16 printable ASCII characters")
    if not 16 <= args.stack <= 2048 or args.stack % 16:
        raise ValueError("stack must be 16–2048 bytes, aligned to 16")
    header = struct.pack(
        "<4sHHIIHHHH16s", b"NRA1", getattr(args, "architecture", ARCH), ABI, args.id, args.version,
        len(code), entry, args.stack, 0, name,
    ) + crc(code)
    Path(args.output).write_bytes(header + crc(header) + code)
    return {"package": args.output, "id": args.id, "version": args.version, "code_bytes": len(code)}


def frame(operation, sequence, payload):
    raw = HEADER.pack(PROTOCOL, operation, sequence, len(payload)) + payload
    wire = bytearray([FLAG])
    for byte in raw + crc(raw):
        if byte in (FLAG, ESC):
            wire.extend((ESC, byte ^ 0x20))
        else:
            wire.append(byte)
    wire.append(FLAG)
    return wire


class Decoder:
    def __init__(self):
        self.body = bytearray()
        self.active = False
        self.escape = False

    def feed(self, data):
        for byte in data:
            if byte == FLAG:
                body = bytes(self.body) if self.active and not self.escape else b""
                self.body.clear()
                self.active = True
                self.escape = False
                if len(body) >= HEADER.size + 4 and crc(body[:-4]) == body[-4:]:
                    version, operation, sequence, length = HEADER.unpack_from(body)
                    payload = body[HEADER.size:-4]
                    if length == len(payload):
                        yield version, operation, sequence, payload
            elif self.active:
                if self.escape:
                    self.escape = False
                    byte ^= 0x20
                    if byte not in (FLAG, ESC):
                        self.active = False
                        continue
                elif byte == ESC:
                    self.escape = True
                    continue
                if len(self.body) == HEADER.size + MAX_REPLY + 4:
                    self.active = False
                else:
                    self.body.append(byte)


@contextlib.contextmanager
def connection(args):
    if args.port:
        try:
            import termios
            import tty
        except ImportError as error:
            raise OSError("the serial CLI currently supports POSIX hosts") from error
        fd = os.open(args.port, os.O_RDWR | os.O_NOCTTY | os.O_NONBLOCK)
        try:
            previous = termios.tcgetattr(fd)
            tty.setraw(fd)
            config = termios.tcgetattr(fd)
            config[2] |= termios.CLOCAL | termios.CREAD
            config[4] = config[5] = termios.B115200
            termios.tcsetattr(fd, termios.TCSANOW, config)
            try:
                yield fd
            finally:
                termios.tcsetattr(fd, termios.TCSANOW, previous)
        finally:
            os.close(fd)
    else:
        with socket.create_connection(("127.0.0.1", args.emulator_port), args.timeout) as connection:
            connection.setblocking(False)
            yield connection.fileno()


def transact(fd, operation, payload, timeout, sequence=1):
    if len(payload) > MAX_INSTALL:
        raise ValueError("request exceeds the maximum package length")
    message = memoryview(frame(operation, sequence, payload))
    deadline = time.monotonic() + timeout
    while message:
        left = max(0, deadline - time.monotonic())
        if not select.select([], [fd], [], left)[1]:
            raise TimeoutError("timed out writing to NriOS")
        try:
            written = os.write(fd, message)
        except BlockingIOError:
            continue
        if written == 0:
            raise OSError("device connection closed")
        message = message[written:]
    decoder = Decoder()
    while True:
        left = max(0, deadline - time.monotonic())
        if not select.select([fd], [], [], left)[0] or left == 0:
            raise TimeoutError("NriOS did not reply")
        try:
            chunk = os.read(fd, 512)
        except BlockingIOError:
            continue
        if not chunk:
            raise OSError("device connection closed")
        for version, reply, received, body in decoder.feed(chunk):
            if reply != operation | 0x80 or received != sequence:
                continue
            if version != PROTOCOL or not body:
                raise ValueError("incompatible or empty response")
            if body[0]:
                raise DeviceStatus(body[0])
            return body[1:]


def metadata(data):
    app_id, version, code_len, entry, stack, name = METADATA.unpack(data)
    return {
        "id": app_id, "version": version, "code_bytes": code_len,
        "entry": entry, "stack_bytes": stack, "name": name.rstrip(b"\0").decode("ascii"),
    }


def security_report(data):
    if len(data) != 2 or any(flag not in (0, 1) for flag in data):
        raise ValueError("invalid device security status")
    return {"signed_application_policy": bool(data[0]), "hardware_unprivileged_mode": bool(data[1])}


def hardware_report(data):
    version, source, known, enabled, boot, chained = struct.unpack("<BBHHBB", data)
    sources = {1: "rp2350", 2: "an505_emulator", 3: "avr_atmega328p", 4: "avr_atmega2560",
               5: "avr_atmega328p_emulator", 6: "avr_atmega2560_emulator",
               7: "esp32_efuse", 8: "esp32s3_efuse", 9: "esp32c3_efuse", 10: "esp32c6_efuse",
               11: "stm32f100_option_bytes", 12: "stm32f405_option_bytes",
               13: "stm32f100_emulator", 14: "stm32f405_emulator"}
    modes = {0: None, 1: "normal", 2: "bootsel", 3: "ram_image", 4: "flash_update", 5: "pc_sp"}
    rp2350_flags = (
        "secure_boot_fuse", "secure_debug_disable_fuse", "debug_disable_fuse",
        "debug_override_set", "all_debug_overrides_locked", "riscv_disable_fuse",
        "glitch_detector_fuse",
    )
    esp_flags = ((0, "secure_boot_fuse"), (2, "jtag_disable_fuse"), (7, "flash_encryption"))
    modern_esp_flags = ((0, "secure_boot_fuse"), (2, "pad_jtag_disable_fuse"), (7, "flash_encryption"),
                        (8, "usb_jtag_disable_fuse"), (9, "soft_jtag_disabled_by_fuses"))
    if source in (3, 4, 5, 6):
        debug = "dwen" if source in (3, 5) else "jtagen"
        fields = enumerate(("bootrst", "spien", debug, "lb1", "lb2", "blb01", "blb02", "blb11", "blb12"), 7)
    elif source in (7, 8, 9, 10):
        fields = esp_flags if source == 7 else modern_esp_flags
    elif source in (11, 12, 13, 14):
        fields = ((7, "flash_read_protected"), (9, "application_flash_write_protected"))
        if source in (12, 14):
            fields += ((8, "flash_read_protection_level_2"),)
    else:
        fields = enumerate(rp2350_flags)
    fields = tuple(fields)
    valid_flags = 0 if source == 2 else sum(1 << bit for bit, _ in fields)
    if (version != 1 or source not in sources or known & ~valid_flags or enabled & ~known
            or boot not in modes or chained not in (0, 1, 2)
            or (source != 1 and (boot or chained))):
        raise ValueError("invalid ECM hardware report")
    return {
        "source": sources[source],
        "boot_mode": modes[boot],
        "chained_boot": None if chained == 0 else chained == 2,
        **{name: (bool(enabled & (1 << bit)) if known & (1 << bit) else None)
           for bit, name in fields},
    }


def ecm_report(args):
    with connection(args) as fd:
        def optional_read(name, parse):
            try:
                return parse(transact(fd, OPS[name], b"", args.timeout))
            except DeviceStatus as error:
                if error.status != 2:
                    raise
                return None

        return {
            "application_policy": optional_read("security", security_report),
            "hardware": optional_read("ecm-report", hardware_report),
        }


def validate_install_target(payload, info):
    """Reject incompatible packages locally before requesting a flash mutation.

    The device remains responsible for signature verification and authorization.
    """
    arch, abi, slots, code_limit, stack_limit, _, _, _ = INFO.unpack(info)
    if not slots:
        raise ValueError("device application storage is unavailable")
    if len(payload) > MAX_INSTALL:
        raise ValueError("package exceeds protocol limit")
    body = payload[68:] if payload.startswith(b"NRS2") else payload
    if len(body) < 48 or body[:4] != b"NRA1":
        raise ValueError("invalid application package")
    target, required_abi, app_id, version, code_len, entry, stack, reserved = struct.unpack_from("<HHIIHHHH", body, 4)
    if target != arch or required_abi != abi:
        raise ValueError("package architecture or ABI does not match connected device")
    if (not app_id or not version or reserved or code_len != len(body) - 48
            or not 4 <= code_len <= code_limit or code_len % 4
            or entry % (4 if arch in (8, 9) else 2) or entry + 2 > code_len
            or not 16 <= stack <= stack_limit or stack % 16):
        raise ValueError("package exceeds device limits or has invalid metadata")
    if crc(body[:44]) != body[44:48] or crc(body[48:]) != body[40:44]:
        raise ValueError("package checksum mismatch")


def device_command(args):
    name = args.command
    if name == "ecm-report":
        return ecm_report(args)
    if name == "install":
        with open(args.package, "rb") as package:
            payload = package.read(MAX_INSTALL + 1)
    elif name in ("run", "remove"):
        payload = struct.pack("<I", args.id)
    elif name == "i2c-transfer":
        write = bytes.fromhex(args.write)
        if not 0x08 <= args.address <= 0x77:
            raise ValueError("I²C address must be in 0x08–0x77")
        if len(write) > 16 or not 0 <= args.read <= 16 or (not write and args.read == 0):
            raise ValueError("I²C transfer requires 1–16 write or read bytes")
        payload = bytes([args.address, len(write), args.read]) + write
    elif name == "spi-transfer":
        tx = bytes.fromhex(args.bytes)
        if not 1 <= len(tx) <= 32:
            raise ValueError("SPI transfer requires 1–32 bytes")
        payload = bytes([args.mode]) + tx
    elif name == "bme280-sample":
        payload = bytes([args.address])
    elif name == "ssd1306-show":
        lines = (args.line1, args.line2)
        if any(len(line) > 16 or any(not " " <= char <= "~" for char in line) for line in lines):
            raise ValueError("SSD1306 lines require at most 16 printable ASCII characters each")
        payload = bytes([args.address, *map(len, lines)]) + "".join(lines).encode("ascii")
    else:
        payload = b""
    with connection(args) as fd:
        if name == "install":
            info = transact(fd, OPS["info"], b"", args.timeout, sequence=1)
            validate_install_target(payload, info)
        data = transact(fd, OPS[name], payload, args.timeout, sequence=2 if name == "install" else 1)
    if name == "info":
        arch, abi, slots, code, stack, flash, sram, registry = INFO.unpack(data)
        return {
            "architecture": {
                1: "esp32c3-rv32imc", 2: "atmega328p-avr5", 3: "atmega2560-avr6",
                4: "stm32f100rb-thumb", 5: "esp32c6-rv32imac", 6: "rp2040-thumb",
                7: "stm32f405-thumb", 8: "esp32-lx6-call0", 9: "esp32s3-lx7-call0",
                10: "rp2350-arm-thumb", 11: "rp2350-rv32imac",
            }.get(arch, arch),
            "abi": abi,
            "slots": slots, "max_code_bytes": code, "max_stack_bytes": stack,
            "flash_bytes": flash, "chip_sram_bytes": sram, "app_store_bytes": registry,
        }
    if name == "list":
        if not data or len(data) != 1 + data[0] * METADATA.size:
            raise ValueError("invalid application list")
        return [metadata(data[index:index + METADATA.size]) for index in range(1, len(data), METADATA.size)]
    if name == "install":
        return metadata(data)
    if name == "run":
        if len(data) < 5 or len(data) != 5 + data[4] * 4:
            raise ValueError("invalid native execution result")
        return {"exit_code": struct.unpack_from("<i", data)[0], "events": list(struct.unpack_from(f"<{data[4]}I", data, 5))}
    if name == "security":
        return security_report(data)
    if name == "i2c-info":
        if len(data) != 5 or data[4] not in (0, 1):
            raise ValueError("invalid I²C capability response")
        sda, scl, write_limit, read_limit, active = data
        return {"sda": sda, "scl": scl, "write_limit": write_limit,
                "read_limit": read_limit, "active": bool(active)}
    if name == "i2c-transfer":
        if len(data) != args.read:
            raise ValueError("invalid I²C transfer response")
        return {"read": data.hex(" ")}
    if name == "spi-info":
        sck, mosi, miso, cs, limit, hz = struct.unpack("<5BI", data)
        return {"sck": sck, "mosi": mosi, "miso": miso, "cs": cs,
                "max_bytes": limit, "clock_hz": hz}
    if name == "spi-transfer":
        if len(data) != len(tx):
            raise ValueError("invalid SPI transfer response")
        return {"read": data.hex(" ")}
    if name == "bme280-info":
        if data != b"\x76\x77":
            raise ValueError("invalid BME280 capability response")
        return {"addresses": [f"0x{value:02x}" for value in data]}
    if name == "bme280-sample":
        temperature, pressure, humidity = struct.unpack("<iII", data)
        return {"temperature_c": temperature / 100, "pressure_pa": pressure,
                "humidity_percent": humidity / 1000}
    if name == "ssd1306-info":
        first, second, width, height, max_text = struct.unpack("<5B", data)
        return {"addresses": [f"0x{value:02x}" for value in (first, second)],
                "width": width, "height": height, "max_text": max_text}
    if name == "ssd1306-show":
        if data:
            raise ValueError("unexpected SSD1306 reply payload")
        return {"updated": f"0x{args.address:02x}"}
    if name == "fault":
        if not data:
            return {"last_fault": None}
        app_id, kind, pc = struct.unpack("<IBI", data)
        kind_name = {1: "hard_fault", 2: "budget_exceeded", 3: "watchdog_reset", 4: "riscv_trap"}.get(kind)
        if kind_name is None:
            raise ValueError("unknown run fault kind")
        return {"app_id": app_id, "kind": kind_name, "pc": None if kind == 3 else pc}
    if data:
        raise ValueError("unexpected response payload")
    return {"removed": args.id}


def uint32(value):
    integer = int(value, 0)
    if not 1 <= integer <= 0xFFFFFFFF:
        raise argparse.ArgumentTypeError("must be an unsigned nonzero 32-bit integer")
    return integer


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    subcommands = parser.add_subparsers(dest="command", required=True)
    pack_parser = subcommands.add_parser("pack")
    pack_parser.add_argument("elf")
    pack_parser.add_argument("output")
    pack_parser.add_argument("--id", type=uint32, required=True)
    pack_parser.add_argument("--name", required=True)
    pack_parser.add_argument("--architecture", type=int, choices=[1, 5, 11], default=1)
    pack_parser.add_argument("--version", type=uint32, required=True)
    pack_parser.add_argument("--stack", type=int, default=512)
    for name in OPS:
        command = subcommands.add_parser(name)
        endpoint = command.add_mutually_exclusive_group(required=True)
        endpoint.add_argument("--port", help="POSIX serial device at 115200 baud")
        endpoint.add_argument("--emulator-port", type=int, help="local emulator UART TCP port")
        command.add_argument("--timeout", type=float, default=3.0)
        if name == "install":
            command.add_argument("package")
        elif name in ("run", "remove"):
            command.add_argument("id", type=uint32)
        elif name == "i2c-transfer":
            command.add_argument("address", type=lambda value: int(value, 0), help="7-bit address, such as 0x50")
            command.add_argument("--write", default="", help="hex bytes to write, such as '10 ab'")
            command.add_argument("--read", type=int, default=0, help="byte count to read")
        elif name == "spi-transfer":
            command.add_argument("bytes", help="hex bytes to transfer, such as '10 ab'")
            command.add_argument("--mode", type=int, choices=range(4), default=0)
        elif name == "bme280-sample":
            command.add_argument("address", type=lambda value: int(value, 0),
                                 choices=[0x76, 0x77], metavar="{0x76,0x77}")
        elif name == "ssd1306-show":
            command.add_argument("address", type=lambda value: int(value, 0),
                                 choices=[0x3c, 0x3d], metavar="{0x3c,0x3d}")
            command.add_argument("line1")
            command.add_argument("line2", nargs="?", default="")
    args = parser.parse_args()
    try:
        result = pack(args) if args.command == "pack" else device_command(args)
    except (OSError, ValueError, struct.error) as error:
        print(f"nrios: {error}", file=sys.stderr)
        return 1
    print(json.dumps(result, indent=2))
    return 0


if __name__ == "__main__":
    sys.exit(main())
