#!/usr/bin/env python3
"""Check the opt-in ESP32-P4 flash fixture; no installed package is executed."""
import argparse
import hashlib
from pathlib import Path
import shutil
import socket
import struct
import tempfile

from p4_probe_qemu import ROOT, boot_probe, nrios

BASE, END, TABLE = 0x110000, 0x114000, 0x8000


def package(ident, version, name, *, arch=12, value=42):
    code = struct.pack("<IIII", (value << 20) | 0x513, 0x13, 0x13, 0x8067)
    header = struct.pack(
        "<4sHHIIHHHH16s", b"NRA1", arch, 1, ident, version, len(code), 0, 64, 0,
        name.encode("ascii"),
    ) + nrios.crc(code)
    return header + nrios.crc(header) + code


def exchange(port, operation, payload=b"", *, expected=0):
    with socket.create_connection(("127.0.0.1", port), timeout=1.5) as conn:
        conn.setblocking(False)
        try:
            result = nrios.transact(conn.fileno(), operation, payload, 2.5)
        except nrios.DeviceStatus as error:
            assert error.status == expected, (operation, expected, error)
            return
        assert expected == 0, (operation, expected, result)
        return result


def entries(port):
    data = exchange(port, 2)
    assert len(data) == 1 + data[0] * nrios.METADATA.size, data
    return {entry[0]: entry[1] for entry in nrios.METADATA.iter_unpack(data[1:])}


def exported(port, ident, expected):
    data = bytearray()
    tag = None
    while len(data) < len(expected):
        packet = exchange(port, 35, struct.pack("<IH", ident, len(data)))
        total, offset, current_tag = struct.unpack_from("<HHI", packet)
        assert total == len(expected) and offset == len(data), packet
        assert tag is None or tag == current_tag, packet
        assert len(packet) > 8, packet
        tag = current_tag
        data.extend(packet[8:])
    assert data == expected, data


def exercise(qemu, image):
    first = package(10, 1, "First")
    update = package(10, 2, "First", value=43)
    peer = package(20, 1, "Peer", value=67)
    with tempfile.TemporaryDirectory(prefix="nrios-p4-storage-") as temp:
        flash = Path(temp) / "fixture.bin"
        original = image.read_bytes()
        shutil.copyfile(image, flash)
        with boot_probe(qemu, flash) as (port, info):
            assert info["abi"] == info["slots"] == info["app_store_bytes"] == 0, info
            assert entries(port) == {}
            exchange(port, 3, package(10, 1, "wrong target", arch=5), expected=4)
            exchange(port, 3, first[:-1] + bytes([first[-1] ^ 1]), expected=5)
            exchange(port, 3, first)
            exchange(port, 3, peer)
            exchange(port, 3, package(30, 1, "full"), expected=7)
            assert entries(port) == {10: 1, 20: 1}
            exchange(port, 3, update)
            exchange(port, 3, first, expected=14)
            exchange(port, 5, struct.pack("<I", 10), expected=3)
            exchange(port, 10, struct.pack("<I", 10), expected=3)
            assert entries(port) == {10: 2, 20: 1}
            exported(port, 10, update)
            exported(port, 20, peer)
        # Retain the completed image and separately emulate a reset during
        # the update's commit record: data is written, commit CRC is erased.
        torn = Path(temp) / "torn-update.bin"
        new_bank = BASE + 4096
        snapshot = flash.read_bytes()
        assert snapshot[new_bank:new_bank + 4] == b"NRS1", snapshot[new_bank:new_bank + 20]
        incomplete = bytearray(snapshot)
        incomplete[new_bank + 16:new_bank + 20] = b"\xff" * 4
        torn.write_bytes(incomplete)
        with boot_probe(qemu, torn) as (port, _):
            assert entries(port) == {10: 1, 20: 1}
            exported(port, 10, first)
            exported(port, 20, peer)
        assert torn.read_bytes() == incomplete
        with boot_probe(qemu, flash) as (port, _):
            assert entries(port) == {10: 2, 20: 1}
            exported(port, 10, update)
            exported(port, 20, peer)
            exchange(port, 4, struct.pack("<I", 10))
            exchange(port, 35, struct.pack("<IH", 10, 0), expected=8)
        with boot_probe(qemu, flash) as (port, _):
            assert entries(port) == {20: 1}
            exported(port, 20, peer)
            exchange(port, 3, package(30, 1, "reused"))
            assert entries(port) == {30: 1, 20: 1}
        final = flash.read_bytes()
        assert final[:BASE] == original[:BASE] and final[END:] == original[END:]
        assert final[BASE:END] != original[BASE:END]

        # A bootable, checksum-correct table with a different data-partition
        # owner must fail closed even with a valid install request.
        wrong = bytearray(original)
        assert wrong[TABLE + 44:TABLE + 60] == b"nrios-p4-fixture"
        wrong[TABLE + 44] = ord("x")
        assert wrong[TABLE + 64:TABLE + 66] == b"\xeb\xeb"
        wrong[TABLE + 80:TABLE + 96] = hashlib.md5(wrong[TABLE:TABLE + 64]).digest()
        flash.write_bytes(wrong)
        with boot_probe(qemu, flash) as (port, _):
            exchange(port, 2, expected=6)
            exchange(port, 3, first, expected=6)
            exchange(port, 4, struct.pack("<I", 10), expected=6)
        assert flash.read_bytes() == wrong, "layout mismatch should not write any sector"
    print("PASS ESP32-P4 storage: install, update, independent peer, reboot, torn commit, remove, confinement, layout denial")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32p4-storage.bin")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    args = parser.parse_args()
    exercise(args.qemu, args.image)
