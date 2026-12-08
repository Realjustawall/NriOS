#!/usr/bin/env python3
"""Run S2-toolchain code in an S3-LX7 CPU-only QEMU fixture; no S2 SoC is emulated."""

import argparse
import json
from pathlib import Path
import re
import socket
import struct
import subprocess
import sys
import tempfile
import time

from lx106_probe import ROOT, monitor

FIXTURE = ROOT / "tests" / "fixtures" / "s2_native"
sys.path.insert(0, str(ROOT / "tools"))
import s2_fixture_package as pkg

FLAGS = pkg.FLAGS
MAILBOX = 0x3FFE_C100


def invoke(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def build_sdk_fixture(gcc, directory):
    results = []
    for label, name, ident, version in (
        ("a", "value_a.cpp", 31, 1), ("b", "value_b.S", 42, 3),
    ):
        work = directory / label
        work.mkdir()
        payload, _ = pkg.compile_app(gcc, [FIXTURE / "app.c", FIXTURE / name], work, ident, version)
        assert payload[:4] == b"S2F1" and payload[:4] != b"NRA1"
        target = directory / f"{label}.s2f"
        target.write_bytes(payload)
        results.append(target)
    damaged = directory / "corrupted.s2f"
    corrupt = bytearray(results[1].read_bytes())
    corrupt[-1] ^= 1
    damaged.write_bytes(corrupt)
    results.append(damaged)

    def rejected(call):
        try:
            call()
        except ValueError:
            return
        raise AssertionError("invalid artifact was accepted")

    # A legitimate C object deliberately containing a stored absolute pointer
    # is not position-independent. Check it without ever executing it.
    bad = directory / "absolute.c"
    bad.write_text("extern int global; int *volatile identity = &global;\n")
    bad_obj = bad.with_suffix(".o")
    invoke(gcc, *FLAGS, "-c", str(bad), "-o", str(bad_obj))
    rejected(lambda: pkg.check_relocatable(bad_obj.read_bytes()))
    image = bytearray((directory / "a" / "app.elf").read_bytes())
    wrong = bytearray(image)
    struct.pack_into("<H", wrong, 18, 40)
    rejected(lambda: pkg.pack(wrong, 31, 1))
    wrong = bytearray(image)
    struct.pack_into("<I", wrong, 24, 1)
    rejected(lambda: pkg.pack(wrong, 31, 1))
    rejected(lambda: pkg.pack(image, 0, 1))
    return results


def simulation_binary(gcc, directory, packages):
    fixture_blobs = directory / "blobs.S"
    declarations = ['.section .rodata.fixture_blobs,"a",@progbits']
    for label, artifact in zip(("a", "b", "corrupted"), packages):
        declarations.extend([
            ".balign 4", f".global fixture_{label},fixture_{label}_end",
            f"fixture_{label}:", f'.incbin "{artifact}"', f"fixture_{label}_end:",
        ])
    fixture_blobs.write_text("\n".join(declarations) + "\n")
    elf = directory / "s2-toolchain-lx7-subset.elf"
    invoke(gcc, *FLAGS, "-mtext-section-literals", "-Isdk",
           f"-Wl,--gc-sections,-T,{FIXTURE / 'sim.ld'}",
           str(FIXTURE / "start.S"), str(FIXTURE / "runner.c"), str(fixture_blobs), "-o", str(elf))
    return elf


def simulate(qemu, elf):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    command = [qemu, "-M", "sim", "-cpu", "esp32s3", "-display", "none", "-serial", "null",
               "-monitor", "none", "-qmp", f"tcp:127.0.0.1:{port},server=on,wait=off",
               "-device", f"loader,file={elf},cpu-num=0"]
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as log:
        proc = subprocess.Popen(command, stdout=log, stderr=log)
        try:
            deadline = time.monotonic() + 8
            while True:
                try:
                    sock = socket.create_connection(("127.0.0.1", port), timeout=0.25)
                    break
                except ConnectionRefusedError:
                    if proc.poll() is not None or time.monotonic() >= deadline:
                        raise
                    time.sleep(0.05)
            with sock, sock.makefile("rwb", buffering=0) as stream:
                sock.settimeout(2)
                assert "QMP" in json.loads(stream.readline())
                monitor(stream, "qmp_capabilities")
                while time.monotonic() < deadline:
                    reply = monitor(stream, "human-monitor-command",
                                    **{"command-line": f"xp /4wx {MAILBOX:#x}"})
                    words = [int(x, 16) for x in re.findall(r"0x([a-fA-F0-9]{8})\b", reply)]
                    if len(words) == 4 and words[0] == 0x53324646:
                        raise AssertionError(f"LX7 subset fixture failed phase {words[1]}")
                    if len(words) == 4 and words[0] == 0x53324650:
                        assert words[1] == 4 and 0x40102000 <= words[2] < 0x40102800
                        assert words[3] - words[2] == pkg.MAX_CODE
                        return
                    time.sleep(0.025)
                raise TimeoutError("no CPU-only fixture completion signature")
        except BaseException:
            log.seek(0)
            print(log.read(), file=sys.stderr)
            raise
        finally:
            proc.terminate()
            try:
                proc.wait(timeout=4)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=4)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gcc", required=True, help="Espressif's xtensa-esp32s2-elf-gcc executable")
    parser.add_argument("--qemu", required=True, help="Espressif QEMU binary with esp32s3 CPU")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="nrios-s2-native-") as work:
        directory = Path(work)
        packages = build_sdk_fixture(args.gcc, directory)
        elf = simulation_binary(args.gcc, directory, packages)
        simulate(args.qemu, elf)
    print("PASS S2 toolchain / S3 LX7 CPU-only: exact CALL0 SDK ABI, two stacks and relocated app bytes")
