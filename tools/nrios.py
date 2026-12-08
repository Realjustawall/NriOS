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
import tempfile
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
OPS.update({"tasks": 9, "start": 10, "stop": 11, "kernel-info": 29, "crashes": 30, "pause": 31, "resume": 32})
OPS.update({"recovery-caps": 33, "recovery": 34, "export": 35})
OPS.update({"autostart": 36, "autostart-set": 37, "autostart-skip": 38})
OPS.update({"pin-owners": 39, "bus-owners": 40})
OPS.update({"module-settings": 41, "module-set": 42, "bme280-saved": 43, "ssd1306-saved": 44})
OPS.update({"boot-retries": 45, "boot-retries-set": 46})
BOOT_RETRY_RECORD = struct.Struct("<IIIB")
OPS.update({"rename-caps": 47, "rename": 47})
OPS["data-caps"] = 48
OPS.update({"module-catalog": 51, "tmp102-sample": 52, "tmp102-profile": 53,
            "tmp102-save": 53, "tmp102-saved": 54})
OPS["stack-usage"] = 55
STACK_RECORD = struct.Struct("<IIBBHH")
TASK_RECORD = struct.Struct("<IBiIIIHBI")
CRASH_RECORD = struct.Struct("<IIIIHB")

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
    29: "bus endpoint is leased by a native application",
    30: "saved module is disabled",
    31: "application revision changed; refresh before retrying",
    32: "invalid I²C module sample format",
}


class DeviceStatus(ValueError):
    def __init__(self, status):
        self.status = status
        super().__init__(ERRORS.get(status, f"device error {status}"))


def decode_boot_retries(data):
    if len(data) < 2 or data[0] > 4 or data[1] > 2 or len(data) != 2 + BOOT_RETRY_RECORD.size * data[1]:
        raise ValueError("invalid boot retry report")
    rules = []
    seen = set()
    for app_id, generation, tag, limit in BOOT_RETRY_RECORD.iter_unpack(data[2:]):
        if not app_id or not generation or limit > 3 or app_id in seen:
            raise ValueError("invalid boot retry rule")
        seen.add(app_id)
        rules.append({"app_id": app_id, "generation": generation, "tag": tag, "retry_limit": limit})
    return {"this_boot": ("idle", "pending", "completed", "skipped", "failed")[data[0]], "rules": rules}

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


def receive_package(request, app_id):
    package = bytearray()
    revision = None
    while revision is None or len(package) < revision[0]:
        chunk = request(OPS["export"], struct.pack("<IH", app_id, len(package)))
        if not 8 < len(chunk) <= MAX_REPLY - 1:
            raise ValueError("invalid export chunk length")
        total, offset, tag = struct.unpack_from("<HHI", chunk)
        if not 52 <= total <= MAX_PACKAGE or offset != len(package) or offset + len(chunk) - 8 > total:
            raise ValueError("invalid export offset or size")
        if revision is not None and revision != (total, tag):
            raise ValueError("application changed during export; retry")
        revision = (total, tag)
        package.extend(chunk[8:])
    if (package[:4] != b"NRA1"
            or struct.unpack_from("<I", package, 8)[0] != app_id
            or struct.unpack_from("<H", package, 16)[0] != len(package) - 48
            or package[40:44] != crc(package[48:])
            or package[44:48] != crc(package[:44])
            or revision[1].to_bytes(4, "little") != crc(package[:40] + package[48:])):
        raise ValueError("exported package failed integrity validation")
    return bytes(package)


def export_package(args):
    with connection(args) as fd:
        package = receive_package(lambda op, data: transact(fd, op, data, args.timeout), args.id)
    output = Path(args.output)
    # Publish atomically and never replace an existing package. If the
    # filesystem has no hard-links, leave the destination untouched.
    with tempfile.NamedTemporaryFile(dir=output.parent, delete=False) as file:
        temporary = Path(file.name)
        try:
            file.write(package)
            file.flush()
            file.close()
            os.link(temporary, output)
        finally:
            temporary.unlink(missing_ok=True)
    return {"exported": args.id, "bytes": len(package), "path": str(output)}


# Keep in step with core/src/package.rs. Probe-only targets are deliberately
# absent even if a diagnostic firmware changes what it reports in INFO.
INSTALL_LIMITS = {
    1: (2048, 2048, 2), 2: (384, 256, 2), 3: (384, 256, 2),
    4: (768, 512, 2), 5: (2048, 2048, 2), 6: (2048, 2048, 2),
    7: (2048, 2048, 2), 8: (2048, 2048, 4), 9: (2048, 2048, 4),
    10: (2048, 2048, 2), 11: (2048, 2048, 2), 15: (768, 512, 2),
}
INSTALL_HEADER = struct.Struct("<4sHHIIHHHH16sII")


def validate_install_package(payload):
    """Check NRA1 structure and integrity, not NRS2 signer authorization."""
    if len(payload) > MAX_INSTALL:
        raise ValueError("package exceeds the protocol size limit")
    body = payload[68:] if payload.startswith(b"NRS2") else payload
    if len(body) < INSTALL_HEADER.size or not body.startswith(b"NRA1"):
        raise ValueError("expected an NRA1 package or an NRS2-wrapped NRA1 package")
    _, arch, abi, ident, version, declared, entry, stack, reserved, label, _, _ = INSTALL_HEADER.unpack_from(body)
    if crc(body[:44]) != body[44:48] or crc(body[48:]) != body[40:44]:
        raise ValueError("package checksum mismatch")
    if arch not in INSTALL_LIMITS or abi != ABI or reserved:
        raise ValueError("unsupported package architecture, ABI, or reserved field")
    max_code, max_stack, alignment = INSTALL_LIMITS[arch]
    code_len = len(body) - INSTALL_HEADER.size
    printable, separator, padding = label.partition(b"\0")
    if (not ident or not version or code_len != declared or not 4 <= code_len <= max_code
            or code_len % 4 or entry % alignment or entry + 2 > code_len
            or not 16 <= stack <= max_stack or stack % 16
            or not printable or any(not 32 <= value <= 126 for value in printable)
            or (separator and any(padding))):
        raise ValueError("invalid application metadata, code length, entry, stack, or name")
    return arch, abi, code_len, stack


def validate_install_target(package, info):
    if len(info) != INFO.size:
        raise ValueError("invalid device INFO response; nothing installed")
    arch, abi, slots, code_limit, stack_limit, _, _, _ = INFO.unpack(info)
    if not slots or code_limit < 4 or stack_limit < 16:
        raise ValueError("device application storage is unavailable")
    target, required_abi, code_len, stack = package
    if (target, required_abi) != (arch, abi):
        raise ValueError("package architecture or ABI does not match the connected device")
    if code_len > code_limit or stack > stack_limit:
        raise ValueError("package code or stack exceeds the connected device limit")


def device_command(args):
    name = args.command
    if name == "ecm-report":
        return ecm_report(args)
    if name == "export":
        return export_package(args)
    if name == "install":
        with open(args.package, "rb") as package:
            payload = package.read(MAX_INSTALL + 1)
        prepared_install = validate_install_package(payload)
    elif name in ("run", "remove", "start", "stop", "pause", "resume"):
        payload = struct.pack("<I", args.id)
        if name == "start":
            if args.restarts is not None:
                payload += bytes([args.weight or 1, args.restarts])
            elif args.weight is not None:
                payload += bytes([args.weight])
    elif name == "autostart-set":
        payload = struct.pack("<IB", args.id, int(args.mode == "on"))
    elif name == "boot-retries-set":
        # Obtain the current exact-revision token before sending the write.
        # The device rejects it if the selection changed in the meantime.
        with connection(args) as stream:
            report = decode_boot_retries(transact(stream, OPS["boot-retries"], b"", args.timeout))
            current = next((entry for entry in report["rules"] if entry["app_id"] == args.id), None)
            if current is None:
                raise ValueError("enable autostart for this revision first")
            payload = BOOT_RETRY_RECORD.pack(args.id, current["generation"], current["tag"], args.limit)
            return decode_boot_retries(transact(stream, OPS[name], payload, args.timeout, sequence=2))
    elif name == "rename":
        label = args.name.encode("ascii")
        if not 1 <= len(label) <= 16 or not label.strip(b" ") or any(not 32 <= v <= 126 for v in label):
            raise ValueError("name must have 1–16 printable ASCII bytes and not be blank")
        with connection(args) as stream:
            token = transact(stream, OPS[name], struct.pack("<I", args.id), args.timeout)
            if len(token) != 42 or struct.unpack_from("<I", token)[0] != args.id or not struct.unpack_from("<I", token, 4)[0]:
                raise ValueError("invalid application rename identity")
            original = metadata(token[12:])
            if original["id"] != args.id:
                raise ValueError("rename token does not match app")
            result = metadata(transact(stream, OPS[name], token[:12] + label, args.timeout, sequence=2))
            if result != {**original, "name": args.name}:
                raise ValueError("rename was not confirmed by the device; refresh the application list")
            return result
    elif name == "module-set":
        flags = int(not args.disable_bme280) | (int(not args.disable_ssd1306) << 1)
        payload = bytes([flags, args.bme280, args.ssd1306])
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
    elif name == "tmp102-sample":
        payload = bytes([3, args.address])
    elif name == "tmp102-save":
        payload = bytes([int(not args.disable), args.address])
    elif name in ("ssd1306-show", "ssd1306-saved"):
        lines = (args.line1, args.line2)
        if any(len(line) > 16 or any(not " " <= char <= "~" for char in line) for line in lines):
            raise ValueError("SSD1306 lines require at most 16 printable ASCII characters each")
        prefix = bytes([args.address]) if name == "ssd1306-show" else b""
        payload = prefix + bytes(map(len, lines)) + "".join(lines).encode("ascii")
    else:
        payload = b""
    with connection(args) as fd:
        operation = OPS[name]
        if name == "start" and args.restarts is not None:
            operation = OPS["recovery-caps"]
        elif name == "start" and args.weight is not None:
            operation = OPS["kernel-info"]
        if name == "install":
            info = transact(fd, OPS["info"], b"", args.timeout, sequence=1)
            validate_install_target(prepared_install, info)
        data = transact(fd, operation, payload, args.timeout, sequence=2 if name == "install" else 1)
    if name == "stack-usage":
        if len(data) < 2 or data[0] != 1 or data[1] > 2 or len(data) != 2 + STACK_RECORD.size * data[1]:
            raise ValueError("invalid task stack report")
        rows, seen = [], set()
        for app_id, version, paused, outside, slot, peak in STACK_RECORD.iter_unpack(data[2:]):
            if (not app_id or app_id in seen or not version or paused > 1 or outside > 1
                    or not 16 <= slot <= 2048 or slot % 16 or (peak != 0xffff and peak > slot)):
                raise ValueError("invalid task stack record")
            seen.add(app_id)
            rows.append({"app_id": app_id, "version": version, "paused": bool(paused),
                         "slot_bytes": slot, "sampled_depth_bytes": None if peak == 0xffff else peak,
                         "observed_outside_slot": bool(outside)})
        return {"method": "sampled_stack_pointer_lower_bound", "tasks": rows}
    if name == "recovery-caps":
        limit, = struct.unpack("<B", data)
        if not 1 <= limit <= 3:
            raise ValueError("invalid maximum restart count")
        return {"max_restarts": limit}
    if name == "recovery":
        if not data or data[0] > 2 or len(data) != 1 + data[0] * 6:
            raise ValueError("invalid recovery status")
        rows = []
        for app_id, limit, attempted in struct.iter_unpack("<IBB", data[1:]):
            if app_id == 0 or not 0 <= attempted <= limit <= 3:
                raise ValueError("invalid recovery record")
            rows.append({"app_id": app_id, "restart_limit": limit, "restarts_attempted": attempted})
        return rows
    if name == "data-caps":
        if len(data) != 2 or not (1 <= data[0] <= 4 and 1 <= data[1] <= 4):
            raise ValueError("invalid application storage capability")
        return {"uint32_keys_per_app": data[0], "write_attempts_per_slot_per_boot": data[1]}
    if name == "rename-caps":
        if data != b"\x10":
            raise ValueError("invalid rename capability")
        return {"max_name_bytes": data[0]}
    if name == "boot-retries":
        return decode_boot_retries(data)
    if name in ("autostart", "autostart-set", "autostart-skip"):
        if len(data) < 2 or data[0] > 4 or data[1] > 2 or len(data) != 2 + 4 * data[1]:
            raise ValueError("invalid autostart state")
        return {"this_boot": ("idle", "pending", "completed", "skipped", "failed")[data[0]],
                "next_boot_app_ids": list(struct.unpack_from(f"<{data[1]}I", data, 2))}
    if name in ("module-settings", "module-set"):
        flags, bme, ssd, reserved, generation = struct.unpack("<BBBBI", data)
        if reserved or flags > 3 or bme not in (0x76, 0x77) or ssd not in (0x3c, 0x3d):
            raise ValueError("invalid module settings response")
        return {"generation": generation, "bme280": {"enabled": bool(flags & 1), "address": f"0x{bme:02x}"},
                "ssd1306": {"enabled": bool(flags & 2), "address": f"0x{ssd:02x}"}}
    if name == "bus-owners":
        if len(data) < 3 or data[0] > 1 or not 1 <= data[1] <= 4 or data[2] > data[1] or len(data) != 3 + 6 * data[2]:
            raise ValueError("invalid bus ownership response")
        rows = []
        seen = set()
        for bus, endpoint, app in struct.iter_unpack("<BBI", data[3:]):
            if not app or (bus, endpoint) in seen or not ((bus == 1 and 8 <= endpoint <= 0x77) or (bus == 2 and endpoint == 0)):
                raise ValueError("invalid bus owner record")
            seen.add((bus, endpoint))
            rows.append({"bus": "I2C" if bus == 1 else "SPI", "endpoint": endpoint, "app_id": app})
        return {"app_claims_available": bool(data[0]), "capacity": data[1], "leases": rows}
    if name == "pin-owners":
        if len(data) < 2 or data[0] > 1 or len(data) != 2 + 6 * data[1]:
            raise ValueError("invalid GPIO ownership response")
        rows = []
        seen = set()
        names = ("free", "management", "pwm", "application")
        for pin, kind, app in struct.iter_unpack("<BBI", data[2:]):
            if pin in seen or kind >= len(names) or (kind == 3) != bool(app):
                raise ValueError("invalid GPIO owner record")
            seen.add(pin)
            rows.append({"pin": pin, "owner": names[kind], "app_id": app or None})
        return {"app_claims_available": bool(data[0]), "pins": rows}
    if name == "crashes":
        if not data or data[0] > 3 or len(data) != 1 + data[0] * CRASH_RECORD.size:
            raise ValueError("invalid crash history size")
        result = []
        for sequence, ident, cause, pc, quanta, kind in CRASH_RECORD.iter_unpack(data[1:]):
            if sequence == 0 or ident == 0 or kind not in (2, 4):
                raise ValueError("invalid crash history record")
            result.append({"sequence": sequence, "app_id": ident, "cause": cause, "pc": pc,
                           "quanta": quanta, "kind": "riscv_trap" if kind == 4 else "budget_exceeded"})
        return result
    if name == "kernel-info":
        minimum, maximum, depth = struct.unpack("<BBB", data)
        if not 1 <= minimum <= maximum or not depth:
            raise ValueError("invalid scheduler capabilities")
        return {"minimum_weight": minimum, "maximum_weight": maximum, "mailbox_depth": depth}
    if name in ("tasks", "start", "stop", "pause", "resume"):
        if len(data) < 2 or len(data) != 2 + data[0] * TASK_RECORD.size or data[1] > 1:
            raise ValueError("invalid task snapshot")
        rows = []
        states = {1: "runnable", 2: "exited", 3: "faulted", 4: "stopped", 5: "budget_exceeded", 6: "paused"}
        for ident, state, exit_code, cause, pc, address, quanta, has_event, event in TASK_RECORD.iter_unpack(data[2:]):
            if state not in states or has_event not in (0, 1):
                raise ValueError("invalid task state")
            rows.append({"id": ident, "state": states[state], "exit_code": exit_code,
                         "cause": cause, "pc": pc, "address": address, "quanta": quanta,
                         "last_event": event if has_event else None})
        return {"isolated": bool(data[1]), "tasks": rows}
    if name == "info":
        arch, abi, slots, code, stack, flash, sram, registry = INFO.unpack(data)
        return {
            "architecture": {
                1: "esp32c3-rv32imc", 2: "atmega328p-avr5", 3: "atmega2560-avr6",
                4: "stm32f100rb-thumb", 5: "esp32c6-rv32imac", 6: "rp2040-thumb",
                7: "stm32f405-thumb", 8: "esp32-lx6-call0", 9: "esp32s3-lx7-call0",
                10: "rp2350-arm-thumb", 11: "rp2350-rv32imac",
                12: "esp32p4-rv32imafc-probe",
                13: "esp32s2-lx7-probe",
                14: "esp8266-lx106-probe",
                15: "stm32f205-netduino2-qemu" if abi else "stm32f205-netduino2-probe",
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
    if name == "module-catalog":
        if len(data) < 2 or data[0] != 1 or len(data) != 2 + data[1] * 4 or data[1] > 15:
            raise ValueError("invalid I²C module catalog")
        modules, seen = [], set()
        for ident, first, last, flags in struct.iter_unpack("<4B", data[2:]):
            if not ident or ident in seen or not 8 <= first <= last <= 0x77:
                raise ValueError("invalid or duplicate I²C module descriptor")
            seen.add(ident)
            modules.append({
                "id": ident, "chip": {1: "BME280", 2: "SSD1306", 3: "TMP102"}.get(ident),
                "addresses": [f"0x{value:02x}" for value in range(first, last + 1)],
                "flags": flags,
            })
        return {"schema": 1, "i2c_modules": modules}
    if name in ("tmp102-profile", "tmp102-save"):
        enabled, address, generation, remaining = struct.unpack("<BBHH", data)
        if enabled not in (0, 1) or not 0x48 <= address <= 0x4b or generation + remaining > 256:
            raise ValueError("invalid TMP102 profile response")
        if name == "tmp102-save" and bytes([enabled, address]) != payload:
            raise ValueError("TMP102 profile was not confirmed")
        return {"enabled": bool(enabled), "address": f"0x{address:02x}",
                "generation": generation, "changes_remaining": remaining}
    if name in ("tmp102-sample", "tmp102-saved"):
        chip, address, mode, units = struct.unpack("<BBBh", data)
        bound = 4096 if mode else 2048
        if (chip != 3 or not 0x48 <= address <= 0x4b or (name == "tmp102-sample" and address != args.address)
                or mode not in (0, 1) or not -bound <= units < bound):
            raise ValueError("invalid TMP102 response")
        return {"address": f"0x{address:02x}", "temperature_c": units / 16, "bits": 13 if mode else 12}
    if name == "bme280-info":
        if data != b"\x76\x77":
            raise ValueError("invalid BME280 capability response")
        return {"addresses": [f"0x{value:02x}" for value in data]}
    if name in ("bme280-sample", "bme280-saved"):
        temperature, pressure, humidity = struct.unpack("<iII", data)
        return {"temperature_c": temperature / 100, "pressure_pa": pressure,
                "humidity_percent": humidity / 1000}
    if name == "ssd1306-info":
        first, second, width, height, max_text = struct.unpack("<5B", data)
        return {"addresses": [f"0x{value:02x}" for value in (first, second)],
                "width": width, "height": height, "max_text": max_text}
    if name in ("ssd1306-show", "ssd1306-saved"):
        if data:
            raise ValueError("unexpected SSD1306 reply payload")
        return {"updated": f"0x{args.address:02x}" if name == "ssd1306-show" else "saved display"}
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
        elif name == "autostart-set":
            command.add_argument("id", type=uint32)
            command.add_argument("mode", choices=("on", "off"))
        elif name == "boot-retries-set":
            command.add_argument("id", type=uint32)
            command.add_argument("limit", type=int, choices=range(4))
        elif name == "rename":
            command.add_argument("id", type=uint32)
            command.add_argument("name")
        elif name == "module-set":
            command.add_argument("--bme280", type=lambda value: int(value, 0), choices=[0x76, 0x77], required=True)
            command.add_argument("--ssd1306", type=lambda value: int(value, 0), choices=[0x3c, 0x3d], required=True)
            command.add_argument("--disable-bme280", action="store_true")
            command.add_argument("--disable-ssd1306", action="store_true")
        elif name == "export":
            command.add_argument("id", type=uint32)
            command.add_argument("output", help="new .nra file; refuses to overwrite an existing file")
        elif name in ("run", "remove", "start", "stop", "pause", "resume"):
            command.add_argument("id", type=uint32)
            if name == "start":
                command.add_argument("--weight", type=int, choices=range(1, 5),
                                     help="RV32 scheduling weight; omit for default firmware behavior")
                command.add_argument("--restarts", type=int, choices=range(4),
                                     help="Retry native faults (opt-in; not applied to exhausted execution budgets)")
        elif name == "i2c-transfer":
            command.add_argument("address", type=lambda value: int(value, 0), help="7-bit address, such as 0x50")
            command.add_argument("--write", default="", help="hex bytes to write, such as '10 ab'")
            command.add_argument("--read", type=int, default=0, help="byte count to read")
        elif name == "spi-transfer":
            command.add_argument("bytes", help="hex bytes to transfer, such as '10 ab'")
            command.add_argument("--mode", type=int, choices=range(4), default=0)
        elif name in ("tmp102-sample", "tmp102-save"):
            command.add_argument("address", type=lambda value: int(value, 0), choices=range(0x48, 0x4c),
                                 metavar="{0x48,0x49,0x4a,0x4b}")
            if name == "tmp102-save":
                command.add_argument("--disable", action="store_true")
        elif name == "bme280-sample":
            command.add_argument("address", type=lambda value: int(value, 0),
                                 choices=[0x76, 0x77], metavar="{0x76,0x77}")
        elif name in ("ssd1306-show", "ssd1306-saved"):
            if name == "ssd1306-show":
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
