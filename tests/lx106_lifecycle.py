#!/usr/bin/env python3
"""Exercise the independent ESP8266 app journal through its SoC-model UART."""
import argparse
from pathlib import Path
import struct
import subprocess
import tempfile

from lx106_probe import ROOT, nrios

BASE, END, MARKER = 0x80000, 0x84000, 0x7F000
FIRST, UPDATE, PEER = 0xF00DA22C, 0xF00DB22C, 0xF00D324C


def package(ident, version, name, word, architecture=14):
    code = struct.pack("<I", word)
    header = struct.pack("<4sHHIIHHHH16s", b"NRA1", architecture, 1, ident, version,
                         len(code), 0, 64, 0, name.encode()) + nrios.crc(code)
    return header + nrios.crc(header) + code


def id_bytes(ident):
    return struct.pack("<I", ident)


def stage(runner, source, after, requests):
    # Every invocation constructs a fresh CPU and flash model, then captures
    # only the updated snapshot; the input file is never edited by the runner.
    encoded = b"".join(nrios.frame(op, i, data) for i, (op, data, _) in enumerate(requests))
    out = subprocess.run([str(runner), str(source), str(after)], input=encoded,
                         stdout=subprocess.PIPE, check=True, timeout=30)
    frames = list(nrios.Decoder().feed(out.stdout))
    assert len(frames) == len(requests), frames
    bodies = []
    for i, ((op, _, status), (version, reply, ident, body)) in enumerate(zip(requests, frames)):
        assert (version, reply, ident, body[0]) == (1, 0x80 | op, i, status), (i, body)
        bodies.append(body[1:])
    assert after.stat().st_size == source.stat().st_size == 0x100000
    return bodies


def listing(body):
    assert len(body) == 1 + body[0] * nrios.METADATA.size
    return {entry[0]: entry[1] for entry in nrios.METADATA.iter_unpack(body[1:])}


def assert_returns(bodies, cases):
    for index, value in cases:
        assert struct.unpack("<iB", bodies[index]) == (value, 0), (index, bodies[index])


def exercise(image, runner):
    first = package(10, 1, "First", FIRST)
    second = package(20, 1, "Peer", PEER)
    update = package(10, 2, "First", UPDATE)
    forged = package(10, 1, "First", PEER)  # Correct CRC, wrong executable.
    bad = first[:-1] + bytes([first[-1] ^ 1])
    a, b = id_bytes(10), id_bytes(20)
    with tempfile.TemporaryDirectory(prefix="nrios-lx106-lifecycle-") as directory:
        root = Path(directory)
        booted, updated, removed = (root / name for name in ("booted.bin", "updated.bin", "removed.bin"))
        bodies = stage(runner, image, booted, [
            (1, b"", 0), (2, b"", 0), (5, a, 8), (3, bad, 5),
            (3, package(10, 1, "First", FIRST, 9), 4), (3, second, 0),
            (3, forged, 0), (5, a, 18), (5, b, 0), (4, a, 0),
            (3, first, 0), (5, a, 0), (5, b, 0), (2, b"", 0),
        ])
        assert bodies[0] == nrios.INFO.pack(14, 0, 0, 0, 0, 0, 0, 0)
        assert listing(bodies[1]) == {} and listing(bodies[13]) == {10: 1, 20: 1}
        assert_returns(bodies, [(8, 67), (11, 42), (12, 67)])

        bodies = stage(runner, booted, updated, [
            (2, b"", 0), (5, a, 0), (5, b, 0), (3, update, 0),
            (3, first, 14), (3, update, 0), (2, b"", 0), (5, a, 0), (5, b, 0),
            (3, package(30, 1, "Third", FIRST), 7), (10, a, 3),
        ])
        assert listing(bodies[0]) == {10: 1, 20: 1} and listing(bodies[6]) == {10: 2, 20: 1}
        assert_returns(bodies, [(1, 42), (2, 67), (7, 43), (8, 67)])

        # The verified update lives in slot A's bank 1 (slot index 1) after the fixture's
        # first two installs/removal. Model a cut just before its commit CRC.
        torn = root / "torn.bin"
        prior = bytearray(updated.read_bytes())
        bank = BASE + 3 * 4096
        assert prior[bank:bank + 4] == b"NRS1" and struct.unpack_from("<I", prior, bank + 4)[0] == 4
        prior[bank + 16:bank + 20] = b"\xff" * 4
        torn.write_bytes(prior)
        checked = root / "torn-checked.bin"
        bodies = stage(runner, torn, checked, [(2, b"", 0), (5, a, 0), (5, b, 0)])
        assert listing(bodies[0]) == {10: 1, 20: 1}
        assert_returns(bodies, [(1, 42), (2, 67)])
        assert checked.read_bytes() == prior

        bodies = stage(runner, updated, removed, [
            (5, a, 0), (5, b, 0), (4, a, 0), (5, a, 8), (5, b, 0), (2, b"", 0),
        ])
        assert_returns(bodies, [(0, 43), (1, 67), (4, 67)])
        assert listing(bodies[5]) == {20: 1}
        bodies = stage(runner, removed, root / "final.bin", [(2, b"", 0), (5, b, 0)])
        assert listing(bodies[0]) == {20: 1}
        assert_returns(bodies, [(1, 67)])

        original = image.read_bytes()
        for snapshot in (booted, updated, removed):
            raw = snapshot.read_bytes()
            assert raw[:BASE] == original[:BASE] and raw[END:] == original[END:]
            assert raw[BASE:END] != original[BASE:END]
        for kind in ("missing", "mismatched"):
            denied = root / f"{kind}.bin"
            raw = bytearray(original)
            if kind == "missing":
                raw[MARKER:MARKER + 32] = b"\xff" * 32
            else:
                raw[MARKER + 20] ^= 0x01
            denied.write_bytes(raw)
            after = root / f"{kind}-after.bin"
            stage(runner, denied, after, [(2, b"", 6), (3, first, 6), (4, a, 6), (5, a, 6)])
            assert after.read_bytes() == raw
    print("PASS ESP8266 lifecycle: install, exact native RUN, reboot, update, torn recovery, marker gate")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--image", type=Path, default=ROOT / "build/esp8266-lifecycle/lifecycle.bin")
    parser.add_argument("--soc-runner", type=Path, default=ROOT / "build/esp8266-probe/soc-runner")
    args = parser.parse_args()
    exercise(args.image.resolve(), args.soc_runner.resolve())
