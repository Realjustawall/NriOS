#!/usr/bin/env python3
"""Verify opt-in durable application diagnostics on disposable QEMU flash."""
from argparse import ArgumentParser
from pathlib import Path
import struct
import tempfile
import time
from types import SimpleNamespace

from qemu_lifecycle import ROOT, boot, nrios, native_package

START = 0x11C000
END = START + 4096
FRAME = struct.Struct("<BBHBB")
RECORD = struct.Struct("<IIIIIHBB")


def decode(data):
    schema, flags, free, quota, count = FRAME.unpack_from(data)
    assert schema == 1 and flags & ~3 == 0 and not (flags & 2)
    assert 0 <= free <= 128 and 0 <= quota <= 4 and count <= 2
    assert len(data) == FRAME.size + count * RECORD.size
    return tuple(RECORD.iter_unpack(data[FRAME.size:])), free, quota


def drive(qemu, flash, model, arch, *, absent=False, reboot=False):
    peer = b"\x13\x05\xb0\x02\x67\x80\x00\x00"  # return 43
    illegal = b"\x01\x00\x00\x00"  # c.nop then illegal instruction
    with boot(qemu, flash, model) as port:
        with nrios.connection(SimpleNamespace(port=None, emulator_port=port, timeout=3.0)) as fd:
            def request(op, body=b""):
                return nrios.transact(fd, op, body, 3.0)

            def unsupported():
                try:
                    request(49)
                except nrios.DeviceStatus as error:
                    assert error.status in (2, 6), error
                else:
                    raise AssertionError("An unapproved journal was exposed")

            def cause_v2_fault():
                assert request(30) == b"\x00"
                request(3, native_package(peer, arch, 21, 1))
                request(3, native_package(illegal, arch, 22, 2))
                try:
                    request(5, struct.pack("<I", 22))
                except nrios.DeviceStatus as error:
                    assert error.status == 11, error
                else:
                    raise AssertionError("Expected controlled illegal-instruction fault")
                assert request(30)[0] == 1

            before = (((1, 22, 2, int.from_bytes(nrios.crc(illegal), "little"), 2, 2, 4, 0),), 127)
            if absent:
                unsupported()
                cause_v2_fault()
                time.sleep(0.65)
                unsupported()
            elif reboot:
                records, free, quota = decode(request(49))
                assert (records, free) == before and quota == 4, (records, free, quota)
                assert request(30) == b"\x00", "volatile history survived reboot"
                apps = request(2)
                assert apps[0] == 2 and len(apps) == 61
                assert dict(struct.unpack_from("<II", apps, at) for at in (1, 31)) == {21: 1, 22: 2}
            else:
                assert decode(request(49)) == ((), 128, 4)
                cause_v2_fault()
                deadline = time.monotonic() + 3
                while True:
                    records, free, quota = decode(request(49))
                    if records:
                        break
                    assert time.monotonic() < deadline, "fault not recorded"
                    time.sleep(0.1)
                assert (records, free) == before and quota == 3, (records, free, quota)
            assert request(5, struct.pack("<I", 21)) == struct.pack("<iB", 43, 0)


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="fault-log-", dir=ROOT / "build") as directory:
        flash = Path(directory) / "flash.bin"
        image = args.image.read_bytes()
        normal = args.normal.read_bytes()
        arch = 1 if args.model == "esp32c3" else 5
        flash.write_bytes(image)
        drive(args.qemu, flash, args.model, arch)
        committed = flash.read_bytes()[START:END]
        assert committed[:4] == b"NRF1" and committed[32:] == b"\xff" * (4096 - 32)
        drive(args.qemu, flash, args.model, arch, reboot=True)
        assert flash.read_bytes()[START:END] == committed

        # Cross pairing the real default and opt-in images tests both independent gates.
        for flags, table in [(normal, image), (image, normal)]:
            mixed = flags[:0x8000] + table[0x8000:0x9000] + flags[0x9000:]
            flash.write_bytes(mixed)
            drive(args.qemu, flash, args.model, arch, absent=True)
            assert flash.read_bytes()[START:END] == mixed[START:END]

        foreign = image[:START] + b"Foreign!" + image[START + 8:]
        flash.write_bytes(foreign)
        drive(args.qemu, flash, args.model, arch, absent=True)
        assert flash.read_bytes()[START:END] == foreign[START:END]
    print(f"PASS {args.model}: journal retention, unaffected peer, independent flash fences, foreign journal untouched")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=["esp32c3", "esp32c6"], required=True)
    parser.add_argument("--qemu", required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--normal", type=Path, required=True)
    exercise(parser.parse_args())
