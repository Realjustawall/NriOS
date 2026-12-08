#!/usr/bin/env python3
"""Check privilege separation on a fresh ESP32-P4 virtual CPU, without flash."""
import argparse
import json
from pathlib import Path
import re
import socket
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
SOURCE = ROOT / "tests" / "fixtures" / "p4_pmp"
MAILBOX = "0x4ff53f00"
PASS, FAIL = 0x4E525041, 0x4E525046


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


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="nrios-p4-pmp-") as directory:
        elf = Path(directory) / "pmp.elf"
        subprocess.run(
            [args.rustc, "--edition", "2024", "--target", "riscv32imafc-unknown-none-elf",
             "-C", "opt-level=s", "-C", "panic=abort", "-C", f"link-arg=-T{SOURCE / 'ram.x'}",
             str(SOURCE / "main.rs"), "-o", str(elf)],
            check=True,
        )
        with socket.socket() as reserve:
            reserve.bind(("127.0.0.1", 0))
            port = reserve.getsockname()[1]
        with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as log:
            process = subprocess.Popen(
                [args.qemu, "-M", "esp32p4", "-display", "none", "-serial", "null",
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
                    status, result = None, ""
                    while time.monotonic() < deadline:
                        result = monitor(stream, "human-monitor-command",
                                         **{"command-line": f"xp /4wx {MAILBOX}"})
                        words = re.findall(r"0x([a-fA-F0-9]{8})\b", result)
                        if len(words) == 4:
                            status, stage, cause, address = map(lambda value: int(value, 16), words)
                            if status == PASS:
                                assert stage == 9
                                return
                            if status == FAIL:
                                raise AssertionError(f"stage {stage}: cause={cause:#x} context={address:#x}")
                        time.sleep(0.025)
                    raise TimeoutError(f"no PMP fixture completion; last status: {status}, {result}")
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


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--rustc", default="rustc")
    exercise(parser.parse_args())
    print("PASS ESP32-P4 reset-state PMP: U-mode ECALL, stack R/W, memory permissions, WFI trap, restored PMP")
