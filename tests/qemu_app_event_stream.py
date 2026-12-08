#!/usr/bin/env python3
"""Check bounded live native app events on disposable C3/C6 QEMU flash."""

from argparse import ArgumentParser
from pathlib import Path
import shutil
import secrets
import time
import struct
import subprocess
import tempfile
from types import SimpleNamespace

from qemu_lifecycle import ROOT, boot, nrios

HEADER = struct.Struct("<BBQII")
ROW = struct.Struct("<IIIII")


def build_producer(directory, app, version, arch, base):
    source = directory / "producer.c"
    source.write_text(f"""
#include "nrios_app.h"
int32_t nrios_app_main(nrios_emit_fn emit, void *ctx) {{
    int denied = 0;
    for (uint32_t i = 0; i < 10; ++i) {{
        if (emit(ctx, {base} + i) != 0) ++denied;
    }}
    return denied;
}}
""")
    elf, package = directory / f"{app}.elf", directory / f"{app}.nra"
    subprocess.run(
        ["clang", "--target=riscv32-unknown-none-elf", "-march=rv32imc", "-mabi=ilp32", "-Os",
         "-ffreestanding", "-fPIC", "-mno-relax", "-nostdlib", "-fuse-ld=lld",
         "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld", "-Isdk", str(source), "-o", str(elf)],
        cwd=ROOT, check=True,
    )
    nrios.pack(SimpleNamespace(elf=elf, output=package, id=app, name=f"producer-{app}",
                              version=version, stack=256, architecture=arch))
    return package.read_bytes()


def get_page(request, boot_id=0, cursor=0):
    data = request(50, struct.pack("<QIQ", boot_id, cursor, secrets.randbits(64) or 1))
    schema, flags, epoch, oldest, newest = HEADER.unpack_from(data)
    assert schema == 1 and epoch and flags in (0, 1)
    rows = list(ROW.iter_unpack(data[HEADER.size:]))
    assert len(rows) <= 2
    return (epoch, flags, oldest, newest), rows


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="app-event-", dir=ROOT / "build") as directory:
        workspace = Path(directory)
        arch = 1 if args.model == "esp32c3" else 5
        a = build_producer(workspace, 21, 2, arch, 1000)
        b = build_producer(workspace, 22, 7, arch, 2000)
        flash = workspace / "flash.bin"
        shutil.copyfile(args.image, flash)
        with boot(args.qemu, flash, args.model) as port:
            with nrios.connection(SimpleNamespace(port=None, emulator_port=port, timeout=3.0)) as fd:
                def request(op, body=b""):
                    return nrios.transact(fd, op, body, 3.0)

                (epoch, flags, oldest, newest), rows = get_page(request)
                assert (flags, oldest, newest, rows) == (0, 0, 0, [])
                assert get_page(request)[0] == (epoch, 0, 0, 0), "a second reader relabeled the boot"
                request(3, a)
                request(3, b)
                for app, base in [(21, 1000), (22, 2000)]:
                    result = request(5, struct.pack("<I", app))
                    assert struct.unpack("<iB8I", result) == (2, 8, *range(base, base + 8))
                    assert request(2)[0] == 2, "read-only management still works"
                    if app == 21:
                        head, first = get_page(request, epoch, 0)
                        assert head == (epoch, 0, 1, 10)
                        assert [(r[1], r[2], r[4]) for r in first] == [(21, 2, 1000), (21, 2, 1001)]

                head, first = get_page(request, epoch, 2)
                assert head == (epoch, 0, 5, 20)
                assert [r[0] for r in first] == [5, 6]
                assert head[2] - 1 - 2 == 2  # exact lost entries for this global cursor
                tail = list(first)
                while tail[-1][0] < 20:
                    _, rows = get_page(request, epoch, tail[-1][0])
                    tail.extend(rows)
                    request(1)  # Interleave normal management on the same connection.
                assert [r[0] for r in tail] == list(range(5, 21))
                assert [r[4] for r in tail if r[1:3] == (21, 2)] == list(range(1004, 1010))
                assert [r[4] for r in tail if r[1:3] == (22, 7)] == list(range(2000, 2010))
                assert all(a[3] <= b[3] for a, b in zip(tail, tail[1:]))

                # Task-start uses the same scheduler tap as synchronous RUN.
                request(10, struct.pack("<I", 21))
                request(10, struct.pack("<I", 22))
                deadline = time.monotonic() + 2
                while True:
                    head, _ = get_page(request, epoch, 20)
                    if head[3] == 40:
                        break
                    assert time.monotonic() < deadline, head
                    time.sleep(0.02)
                assert request(2)[0] == 2
        with boot(args.qemu, flash, args.model) as port:
            with nrios.connection(SimpleNamespace(port=None, emulator_port=port, timeout=3.0)) as fd:
                def request(op, body=b""):
                    return nrios.transact(fd, op, body, 3.0)
                request(5, struct.pack("<I", 22))
                # Test with a stale cursor below the new head: cursor rewind
                # alone cannot tell the two boots apart.
                head, rows = get_page(request, epoch, 4)
                assert head[1:] == (1, 1, 10)
                assert head[0] != epoch, "boot correlation did not change"
                assert [(r[0], r[1], r[2], r[4]) for r in rows] == [(1, 22, 7, 2000), (2, 22, 7, 2001)]
                assert request(2)[0] == 2, "reboot must not erase installed apps"
        if args.normal:
            shutil.copyfile(args.normal, flash)
            with boot(args.qemu, flash, args.model) as port:
                with nrios.connection(SimpleNamespace(port=None, emulator_port=port, timeout=3.0)) as fd:
                    try:
                        nrios.transact(fd, 50, struct.pack("<QIQ", 0, 0, 1), 3.0)
                    except nrios.DeviceStatus as error:
                        assert error.status in (2, 6), error
                    else:
                        raise AssertionError("Default firmware exposed the optional stream")
    print(f"PASS {args.model}: independent event producers, legacy RUN, bounded loss, attribution and reset")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--model", choices=["esp32c3", "esp32c6"], required=True)
    parser.add_argument("--qemu", required=True)
    parser.add_argument("--image", type=Path, required=True)
    parser.add_argument("--normal", type=Path)
    exercise(parser.parse_args())
