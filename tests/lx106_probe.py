#!/usr/bin/env python3
"""Check the real ESP8266 probe image and a separate LX106 CPU-only QEMU test."""
import argparse
import json
from pathlib import Path
import re
import socket
import struct
import subprocess
import tempfile
import time

from s2_probe import ROOT, exercise_decoder, nrios

IRAM = 0x40100000
DRAM = 0x3FFE8000
MAILBOX = 0x3FFEC100
PASS, FAIL = 0x4E524C58, 0x4E524C46


def inspect_artifacts(elf, image):
    assert elf[:7] == b"\x7fELF\x01\x01\x01"
    header = struct.unpack_from("<HHIIIIIHHHHHH", elf, 16)
    kind, machine, _, entry, phoff, shoff, _, ehsize, phsize, phnum, shsize, shnum, _ = header
    assert (kind, machine, ehsize, phsize, phnum, shsize) == (2, 94, 52, 32, 2, 40)
    loaded = {}
    for index in range(phnum):
        typ, offset, vaddr, paddr, filesize, memsize, flags, _ = struct.unpack_from(
            "<IIIIIIII", elf, phoff + index * phsize)
        assert typ == 1 and paddr == vaddr and vaddr not in loaded
        assert vaddr in (IRAM, DRAM) and flags == (5 if vaddr == IRAM else 6)
        assert filesize <= memsize <= 16 * 1024 and (not filesize or offset + filesize <= len(elf))
        loaded[vaddr] = elf[offset:offset + filesize]
    assert set(loaded) == {IRAM, DRAM} and not loaded[DRAM]
    assert IRAM <= entry < IRAM + len(loaded[IRAM])
    for index in range(shnum):
        _, shtype, flags = struct.unpack_from("<III", elf, shoff + index * shsize)
        assert shtype not in (4, 9), "linked probe still contains relocations"
        assert flags & 0x5 != 0x5, "writable executable section"

    magic, count, mode, size_frequency, image_entry = struct.unpack_from("<BBBBI", image)
    assert (magic, count, mode, size_frequency, image_entry) == (0xE9, 1, 2, 0x20, entry)
    address, length = struct.unpack_from("<II", image, 8)
    payload = image[16:16 + length]
    assert address == IRAM and 0 < length <= 16 * 1024 and length % 4 == 0
    code = loaded[IRAM]
    assert payload[:len(code)] == code and not any(payload[len(code):])
    end = (16 + length) | 15
    checksum = 0xef
    for byte in payload:
        checksum ^= byte
    assert end == len(image) - 1 and image[end] == checksum


def monitor(stream, command, **arguments):
    stream.write(json.dumps({"execute": command, "arguments": arguments}).encode() + b"\n")
    while True:
        line = stream.readline()
        if not line:
            raise RuntimeError("QEMU monitor closed")
        message = json.loads(line)
        if "return" in message:
            return message["return"]
        if "error" in message:
            raise RuntimeError(message["error"])


def simulate(args, temporary):
    elf = temporary / "lx106-isa.elf"
    sources = ROOT / "tests" / "fixtures" / "lx106"
    compile_command = [
        args.gcc, "-mtext-section-literals", "-Iports/common", "-nostdlib", "-ffreestanding",
        "-fno-builtin", "-Os", "-Wall", "-Wextra", "-Werror", "-ffunction-sections",
        "-fdata-sections", "-Wl,--gc-sections,-T,ports/esp8266/probe.ld",
        "ports/esp8266/start.S", "ports/esp8266/native.S", "ports/common/serial_probe.c",
        *(str(sources / name) for name in ("main.c", "app_a.c", "app_b.c")),
        "-o", str(elf),
    ]
    subprocess.run(compile_command, cwd=ROOT, check=True)
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as log:
        process = subprocess.Popen(
            [args.qemu, "-M", "sim", "-cpu", "lx106", "-display", "none", "-serial", "null",
             "-monitor", "none", "-qmp", f"tcp:127.0.0.1:{port},server=on,wait=off",
             "-device", f"loader,file={elf},cpu-num=0"],
            stdout=log, stderr=log,
        )
        try:
            deadline = time.monotonic() + 8
            while True:
                try:
                    connection = socket.create_connection(("127.0.0.1", port), timeout=0.25)
                    break
                except ConnectionRefusedError:
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise
                    time.sleep(0.05)
            with connection, connection.makefile("rwb", buffering=0) as stream:
                connection.settimeout(2)
                assert "QMP" in json.loads(stream.readline())
                monitor(stream, "qmp_capabilities")

                def read_mmio(address, count, size):
                    result = monitor(stream, "human-monitor-command",
                                     **{"command-line": f"xp /{count}{size}x {address:#x}"})
                    digits = 8 if size == "w" else 2
                    return [int(word, 16) for word in re.findall(
                        rf"0x([a-fA-F0-9]{{{digits}}})\b", result)]

                while time.monotonic() < deadline:
                    words = read_mmio(MAILBOX, 5, "w")
                    if len(words) == 5 and words[0] == FAIL:
                        raise AssertionError(f"LX106 stack fixture failed: {words}")
                    if len(words) == 5 and words[0] == PASS:
                        assert words[1:4] == [86, 36, 106], words
                        assert 0 < words[4] <= 66
                        wire = bytes(read_mmio(MAILBOX + 20, words[4], "b"))
                        expected = b"\0" + nrios.INFO.pack(14, 0, 0, 0, 0, 0, 0, 0)
                        assert list(nrios.Decoder().feed(wire)) == [(1, 0x81, 0x7e7d, expected)]
                        return
                    time.sleep(0.025)
                raise TimeoutError("no LX106 fixture completion")
        except BaseException:
            log.seek(0)
            print(log.read())
            raise
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=5)


def exercise_soc(args):
    info_request = nrios.frame(1, 0x7e7d, b"")
    bad = bytearray(nrios.frame(1, 7, b""))
    bad[1] ^= 0x01
    requests = info_request + bad
    for op, payload in ((2, b""), (3, b"not a package"), (4, bytes(4)), (5, bytes(4))):
        requests += nrios.frame(op, op + 10, payload)
    requests += info_request
    wire = subprocess.run(
        [str(args.soc_runner.resolve()), str(args.image.resolve())],
        input=requests, stdout=subprocess.PIPE, timeout=15, check=True,
    ).stdout
    expected_info = (1, 0x81, 0x7e7d, b"\0" + nrios.INFO.pack(14, 0, 0, 0, 0, 0, 0, 0))
    expected = [expected_info] + [(1, op | 0x80, op + 10, b"\x03") for op in range(2, 6)]
    assert list(nrios.Decoder().feed(wire)) == expected + [expected_info]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    out = ROOT / "build/esp8266-probe"
    parser.add_argument("--elf", type=Path, default=out / "probe.elf")
    parser.add_argument("--image", type=Path, default=out / "probe-0x00000.bin")
    parser.add_argument("--gcc", default="xtensa-lx106-elf-gcc")
    parser.add_argument("--qemu", default="qemu-system-xtensa")
    parser.add_argument("--cc", default="cc")
    parser.add_argument("--soc-runner", type=Path)
    args = parser.parse_args()
    inspect_artifacts(args.elf.read_bytes(), args.image.read_bytes())
    with tempfile.TemporaryDirectory(prefix="nrios-lx106-probe-") as directory:
        temporary = Path(directory)
        exercise_decoder(args.cc, temporary, architecture=14)
        simulate(args, temporary)
    print("PASS ESP8266: ROM image structure; LX106 QEMU CALL0 stacks, peer returns, and probe framing")
    if args.soc_runner:
        exercise_soc(args)
        print("PASS ESP8266 SoC model: packaged probe entry, UART framing, mutation rejection, unchanged flash")
