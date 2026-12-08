#!/usr/bin/env python3
"""Boot the read-only ESP32-P4 bring-up firmware from flash and query UART0."""
import argparse
from contextlib import contextmanager
from pathlib import Path
import shutil
import socket
import subprocess
import tempfile
import time

from qemu_lifecycle import ROOT, cli, nrios


def check_selftest(port, process):
    deadline = time.monotonic() + 10
    while True:
        try:
            conn = socket.create_connection(("127.0.0.1", port), timeout=0.25)
            break
        except ConnectionRefusedError:
            if process.poll() is not None or time.monotonic() >= deadline:
                raise
            time.sleep(0.05)
    with conn:
        output = bytearray()
        while time.monotonic() < deadline and len(output) < 8192:
            conn.settimeout(max(0.01, deadline - time.monotonic()))
            chunk = conn.recv(512)
            if not chunk:
                break
            output.extend(chunk)
            if b"NriOS P4 CLIC selftest: PASS" in output:
                return
            if b"NriOS P4 CLIC selftest: FAIL" in output:
                break
        raise AssertionError(output.decode("ascii", "replace"))


@contextmanager
def boot_probe(qemu, flash, *, selftest=False):
    with socket.socket() as reservation:
        reservation.bind(("127.0.0.1", 0))
        port = reservation.getsockname()[1]
    with tempfile.TemporaryFile(mode="w+t", encoding="utf-8") as log:
        process = subprocess.Popen(
            [qemu, "-M", "esp32p4", "-display", "none", "-monitor", "none",
             "-drive", f"file={flash},if=mtd,format=raw",
             "-serial", f"tcp:127.0.0.1:{port},server=on,wait={'on' if selftest else 'off'},nodelay=on"],
            stdout=log, stderr=log,
        )
        try:
            if selftest:
                check_selftest(port, process)
            deadline = time.monotonic() + 14
            while True:
                try:
                    info = cli(port, "info", timeout=0.8)
                    break
                except RuntimeError:
                    if process.poll() is not None or time.monotonic() >= deadline:
                        raise
                    time.sleep(0.1)
            yield port, info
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


def exercise(qemu, image, *, selftest=False):
    with tempfile.TemporaryDirectory(prefix="nrios-p4-") as directory:
        flash = Path(directory) / "flash.bin"
        shutil.copyfile(image, flash)
        with boot_probe(qemu, flash, selftest=selftest) as (port, info):
            assert info == {
                "architecture": "esp32p4-rv32imafc-probe", "abi": 0, "slots": 0,
                "max_code_bytes": 0, "max_stack_bytes": 0, "flash_bytes": 4 * 1024 * 1024,
                "chip_sram_bytes": 0, "app_store_bytes": 0,
            }, info
            # Unsupported mutations and malformed discovery get no success.
            with socket.create_connection(("127.0.0.1", port), timeout=1.5) as conn:
                conn.setblocking(False)
                for sequence, (operation, payload) in enumerate(
                    ((1, b"x"), (3, b"example"), (4, b"\x01\x00\x00\x00"), (5, b"")), 2
                ):
                    try:
                        nrios.transact(conn.fileno(), operation, payload, 1.5, sequence)
                    except nrios.DeviceStatus as error:
                        assert error.status == 3, error
                    else:
                        raise AssertionError(f"probe accepted operation {operation}")
                assert nrios.transact(conn.fileno(), 1, b"", 1.5)[0:2] == b"\x0c\x00"
        assert flash.read_bytes() == image.read_bytes(), "probe changed its flash image"
    if selftest:
        print("PASS ESP32-P4 CLIC: integer contexts, timer preemption, faults, restored CSRs, inherited PMP respected")
    print("PASS ESP32-P4 QEMU: ROM/bootloader, UART INFO, unsupported commands rejected, unchanged flash")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--clic-selftest", action="store_true")
    args = parser.parse_args()
    image = args.image or ROOT / "build" / (
        "nrios-esp32p4-clic.bin" if args.clic_selftest else "nrios-esp32p4-probe.bin"
    )
    exercise(args.qemu, image, selftest=args.clic_selftest)
