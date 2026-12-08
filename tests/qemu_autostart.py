#!/usr/bin/env python3
"""Verify opt-in selection survives warm/cold simulator boots without inheriting revisions."""
import argparse
import json
from contextlib import contextmanager
from pathlib import Path
import shutil
import struct
import subprocess
import sys
import tempfile
import time

from qemu_scheduler import ROOT, boot, nrios, parse


@contextmanager
def session(args, flash):
    with boot(args.qemu, flash, args.model) as port:
        endpoint = argparse.Namespace(port=None, emulator_port=port, timeout=3.0)
        with nrios.connection(endpoint) as fd:
            yield lambda op, data=b"": nrios.transact(fd, op, data, 3)


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="autostart-") as work:
        flash = Path(work) / "flash.bin"
        shutil.copyfile(args.image, flash)
        counter, updated, signal = [(args.apps / f"{name}.nra").read_bytes()
                                    for name in ("counter", "counter-v2", "signal")]
        first = struct.pack("<I", 1)
        with session(args, flash) as request:
            assert request(36) == bytes([0, 0])
            request(3, counter)
            request(3, signal)
            assert request(37, first + bytes([1])) == bytes([0, 1]) + first
            assert parse(request(9))[1] == {}, "explicit enable is for the next boot"

        with session(args, flash) as request:
            assert request(36) == bytes([1, 1]) + first
            assert request(38) == bytes([3, 1]) + first
            time.sleep(3.2)
            assert parse(request(9))[1] == {}, "skip must cancel this boot, not erase the selection"

        with session(args, flash) as request:
            deadline = time.monotonic() + 8
            while True:
                assert time.monotonic() < deadline
                tasks = parse(request(9))[1]
                if tasks.get(1, (0,))[0] == 2:
                    assert tasks[1][-1] == 101 and 2 not in tasks, tasks
                    break
                time.sleep(0.05)
            assert request(36) == bytes([2, 1]) + first
            request(3, updated)
            assert request(36) == bytes([2, 0])

        with session(args, flash) as request:
            assert request(36) == bytes([0, 0])
            assert parse(request(9))[1] == {}
            request(37, first + bytes([1]))
            request(4, first)
            request(3, updated)
            assert request(36) == bytes([0, 0])
            request(37, first + bytes([1]))
            request(37, first + bytes([0]))

        with session(args, flash) as request:
            assert request(36) == bytes([0, 0])
            assert parse(request(9))[1] == {}
            assert request(2)[0] == 2

        # A corrupt registry must not prevent manual management, and must
        # never be mistaken for an approved autostart entry.
        with flash.open("r+b") as image:
            for offset in (0x116000, 0x117000):
                image.seek(offset)
                image.write(b"\x00" * 36)
        with session(args, flash) as request:
            try:
                request(36)
            except nrios.DeviceStatus as error:
                assert error.status == 6, error.status
            else:
                raise AssertionError("corrupt boot registry was treated as available")
            assert not parse(request(9))[1]
            assert request(2)[0] == 2
            assert struct.unpack_from("<i", request(5, first))[0] == 302

def exercise_retries(args):
    from riscv_recovery import assemble
    with tempfile.TemporaryDirectory(prefix="boot-retries-") as directory:
        work = Path(directory)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        arch = {"esp32c3": 1, "esp32c6": 5}[args.model]
        crashing = assemble(work, arch)
        updated = work / "recovery-v2.nra"
        nrios.pack(argparse.Namespace(elf=work / "recovery.elf", output=updated, id=41, name="Recovery",
                                      version=2, stack=512, architecture=arch))
        peer = (args.apps / "counter.nra").read_bytes()
        first, second = struct.pack("<I", 41), struct.pack("<I", 1)

        def expect_denied(action, status):
            try:
                action()
            except nrios.DeviceStatus as error:
                assert error.status == status, error.status
            else:
                raise AssertionError(f"expected denial {status}")

        with session(args, flash) as request:
            request(3, crashing)
            request(3, peer)
            assert request(45) == b"\0\0"
            request(37, first + b"\1")
            request(37, second + b"\1")
            rules = nrios.decode_boot_retries(request(45))["rules"]
            assert [(rule["app_id"], rule["retry_limit"]) for rule in rules] == [(41, 0), (1, 0)]
            token = request(45)[2:14]
            expect_denied(lambda: request(46, token + bytes([4])), 3)
            assert nrios.decode_boot_retries(request(46, token + bytes([2])))["rules"][0]["retry_limit"] == 2
            # Repeated enable is idempotent and preserves the exact selection.
            request(37, first + b"\1")
            assert nrios.decode_boot_retries(request(45))["rules"][0]["retry_limit"] == 2
            assert not parse(request(9))[1]

        with session(args, flash) as request:
            assert request(45)[0] == 1
            request(38)
            time.sleep(3.2)
            assert not parse(request(9))[1]
            assert nrios.decode_boot_retries(request(45))["rules"][0]["retry_limit"] == 2

        with session(args, flash) as request:
            assert nrios.decode_boot_retries(request(45))["rules"][0]["retry_limit"] == 2
            deadline = time.monotonic() + 8
            while True:
                assert time.monotonic() < deadline
                tasks = parse(request(9))[1]
                if tasks.get(41, (0,))[0] == 3 and tasks.get(1, (0,))[0] == 2:
                    break
                time.sleep(0.05)
            records = {app: (limit, tries) for app, limit, tries in struct.iter_unpack("<IBB", request(34)[1:])}
            assert records == {41: (2, 2), 1: (0, 0)}, records
            assert len(tuple(nrios.CRASH_RECORD.iter_unpack(request(30)[1:]))) == 3
            # The replacement never inherits a boot or retry selection. A
            # stale token must remain invalid even after explicitly reselecting it.
            request(3, updated.read_bytes())
            assert [rule["app_id"] for rule in nrios.decode_boot_retries(request(45))["rules"]] == [1]
            request(37, first + b"\1")
            expect_denied(lambda: request(46, token + bytes([3])), 8)
            current = next(r for r in nrios.decode_boot_retries(request(45))["rules"] if r["app_id"] == 41)
            assert current["retry_limit"] == 0
            request(4, first)
            assert [rule["app_id"] for rule in nrios.decode_boot_retries(request(45))["rules"]] == [1]

        with boot(args.qemu, flash, args.model) as port:
            common = [sys.executable, ROOT / "tools/nrios.py"]
            options = ["--emulator-port", str(port)]
            report = json.loads(subprocess.check_output([*common, "boot-retries-set", *options, "1", "3"]))
            assert report["rules"][0]["retry_limit"] == 3
        with session(args, flash) as request:
            assert nrios.decode_boot_retries(request(45))["rules"][0]["retry_limit"] == 3

def check_legacy_layout(args):
    with tempfile.TemporaryDirectory(prefix="autostart-legacy-") as work:
        work = Path(work)
        flash = work / "flash.bin"
        shutil.copyfile(args.image, flash)
        csv, table = work / "legacy.csv", work / "legacy.bin"
        csv.write_text("\n".join(line for line in (ROOT / "firmware/partitions.csv").read_text().splitlines()
                                 if not line.startswith("nrios-boot,")) + "\n")
        subprocess.run([args.espflash, "partition-table", "--to-binary", "--skip-update-check",
                         "--output", str(table), str(csv)], check=True)
        with flash.open("r+b") as image:
            image.seek(0x8000)
            image.write(table.read_bytes().ljust(4096, b"\xff"))
        with session(args, flash) as request:
            try:
                request(36)
            except nrios.DeviceStatus as error:
                assert error.status == 6, error.status
            else:
                raise AssertionError("autostart unexpectedly available without its partition")
            request(3, (args.apps / "counter.nra").read_bytes())
            assert struct.unpack_from("<i", request(5, struct.pack("<I", 1)))[0] == 102
    print(f"PASS {args.model}: legacy partition layout safely disables autostart")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--apps", type=Path, default=ROOT / "build/apps")
    parser.add_argument("--check-legacy", action="store_true")
    parser.add_argument("--espflash", default="espflash")
    args = parser.parse_args()
    exercise(args)
    exercise_retries(args)
    if args.check_legacy:
        check_legacy_layout(args)
    print(f"PASS {args.model}: boot opt-in, skip, exact revision binding, persisted bounded retries, stale-token rejection, disable and corrupt-registry fail-closed boot")
