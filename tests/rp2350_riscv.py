#!/usr/bin/env python3
"""Exercise the RP2350 RISC-V ABI on QEMU virt's CPU, UART and timer."""
import argparse
from contextlib import contextmanager
import os
from pathlib import Path
import socket
import struct
import subprocess
import sys
import tempfile
import time
import unittest

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "tools"))
import nrios

TASK = struct.Struct("<IBiIIIHBI")


def app(directory, name, app_id, version, source, define):
    elf, package = (directory / f"{name}{suffix}" for suffix in (".elf", ".nra"))
    subprocess.run([
        "clang", "--target=riscv32-unknown-none-elf", "-march=rv32imac", "-mabi=ilp32",
        "-Os", "-ffreestanding", "-ffunction-sections", "-fdata-sections", "-fPIC",
        "-nostdlib", "-fuse-ld=lld", "-Wl,--no-relax,--gc-sections,-T,sdk/rv32-app.ld",
        "-Isdk", f"-D{define}", source, "-o", str(elf),
    ], cwd=ROOT, check=True)
    subprocess.run([
        sys.executable, ROOT / "tools/nrios.py", "pack", elf, package,
        "--architecture", "11", "--id", str(app_id), "--version", str(version), "--name", name,
    ], cwd=ROOT, check=True, stdout=subprocess.DEVNULL)
    return package.read_bytes()


def exercise(request, directory):
    healthy = app(directory, "Healthy", 1, 1, "examples/counter.c", "APP_VALUE=101")
    updated = app(directory, "Healthy", 1, 2, "examples/counter.c", "APP_VALUE=202")
    spin = app(directory, "Spin", 2, 1, "examples/task.c", "TASK_SPIN")
    fault = app(directory, "Fault", 1, 3, "examples/task.c", "TASK_FAULT")
    first = struct.pack("<I", 1)
    second = struct.pack("<I", 2)
    assert nrios.INFO.unpack(request(1)) == (11, 1, 2, 2048, 2048, 0, 16 * 1024**2, 0)
    assert request(12) == b"\0\0"
    assert request(2) == b"\0"
    assert request(28) == b""
    # QEMU virt has no Pico GPIO, PWM, ADC, bus controllers or Boot ROM.
    # Keep capability discovery honest even when the board image supports them.
    for operation in (6, 13, 15, 17, 21, 23, 25, 27):
        try:
            request(operation)
        except nrios.DeviceStatus as error:
            assert error.status == 2, (operation, error.status)
        else:
            raise AssertionError(f"Unmodeled operation {operation} reported available")
    request(3, healthy)
    request(3, spin)
    assert struct.unpack("<iBI", request(5, first)) == (102, 1, 101)
    request(3, updated)
    assert struct.unpack("<iBI", request(5, first)) == (203, 1, 202)
    request(3, fault)
    with unittest.TestCase().assertRaisesRegex(nrios.DeviceStatus, "faulted or exceeded"):
        request(5, first)
    app_id, kind, pc = struct.unpack("<IBI", request(20))
    location = request(28)
    offset, = struct.unpack_from("<H", location, 12)
    assert (app_id, kind) == (1, 4) and pc % 2 == 0 and offset < len(fault[48:])
    assert location[:12] == struct.pack("<II", 1, 3) + nrios.crc(fault[48:])
    request(10, second)
    started = request(10, first)
    states = {values[0]: values[1] for values in TASK.iter_unpack(started[2:])}
    assert states == {1: 1, 2: 1}, states
    deadline = time.monotonic() + 4
    while True:
        reply = request(9)
        assert not reply[1]
        states = {values[0]: values for values in TASK.iter_unpack(reply[2:])}
        if states[1][1] == 3 and states[2][1] == 5:
            assert states[1][3] == 2  # Illegal instruction trap.
            assert states[2][6:9] == (64, 1, 606)
            break
        assert time.monotonic() < deadline, states
    app_id, kind, _ = struct.unpack("<IBI", request(20))
    assert (app_id, kind) == (2, 2)
    assert request(28)[:12] == struct.pack("<II", 2, 1) + nrios.crc(spin[48:])
    request(3, updated)
    assert struct.unpack("<iBI", request(5, first)) == (203, 1, 202)
    request(10, second)
    stopped = request(11, second)
    assert any(values[:2] == (2, 4) for values in TASK.iter_unpack(stopped[2:]))
    request(4, second)
    request(4, first)
    assert request(2) == b"\0"


@contextmanager
def boot(qemu, firmware, cpu="rv32"):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    with tempfile.TemporaryFile() as logs:
        sim = subprocess.Popen([
            qemu, "-M", "virt", "-cpu", cpu, "-m", "16M", "-smp", "1", "-bios", "none",
            "-kernel", firmware, "-display", "none", "-monitor", "none",
            "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on",
        ], stdout=logs, stderr=logs)
        try:
            time.sleep(0.25)
            endpoint = argparse.Namespace(command="info", port=None, emulator_port=port, timeout=3.0)
            assert nrios.device_command(endpoint)["architecture"] == "rp2350-rv32imac"
            with nrios.connection(endpoint) as fd:
                yield lambda op, data=b"": nrios.transact(fd, op, data, 3)
        except BaseException:
            logs.seek(0)
            print(logs.read().decode(errors="replace"), file=sys.stderr)
            raise
        finally:
            if sim.poll() is None:
                sim.terminate()
                sim.wait(timeout=5)


def verify_signed(qemu):
    signer = [sys.executable, ROOT / "tools/signed-app.py"]
    check = unittest.TestCase().assertRaisesRegex
    with tempfile.TemporaryDirectory(prefix="nrios-hazard3-signed-") as temporary:
        work = Path(temporary)
        private, public = work / "release.pem", work / "public.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", private], check=True)
        subprocess.run(["openssl", "pkey", "-in", private, "-pubout", "-out", public], check=True)
        public_hex = subprocess.check_output([*signer, "public-key", public], text=True).strip()
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", work / "target")).resolve()
        env = dict(os.environ, NRIOS_ED25519_PUBKEY_HEX=public_hex,
                   NRIOS_SIGNED_OUTPUT_DIR=str(work), CARGO_TARGET_DIR=str(target_dir))
        subprocess.run(["ports/rp2350/build.sh", "--riscv-signed", public], cwd=ROOT, env=env, check=True)
        assert (work / "nrios-hazard3-signed.uf2").stat().st_size > 512
        triple = "riscv32imac-unknown-none-elf"
        subprocess.run([
            "cargo", "build", "--manifest-path", "ports/rp2350/Cargo.toml", "--locked", "--release",
            "--target", triple, "--no-default-features", "--features", "rv-virt,protected-pmp,signed-apps",
            "--bin", "nrios-rp2350-riscv",
        ], cwd=ROOT, env=env, check=True)
        firmware = target_dir / triple / "release/nrios-rp2350-riscv"

        def signed(body):
            unsigned, envelope = work / "input.nra", work / "output.nrs"
            unsigned.write_bytes(body)
            envelope.unlink(missing_ok=True)
            subprocess.run([*signer, "sign", unsigned, private, envelope], check=True)
            return envelope.read_bytes()

        healthy = app(work, "Healthy", 1, 1, "examples/counter.c", "APP_VALUE=101")
        initial = signed(healthy)
        updated = signed(app(work, "Healthy", 1, 2, "examples/counter.c", "APP_VALUE=202"))
        conflicting = signed(app(work, "Healthy", 1, 2, "examples/counter.c", "APP_VALUE=303"))
        spinning = signed(app(work, "Spin", 2, 1, "examples/task.c", "TASK_SPIN"))
        first, second = struct.pack("<I", 1), struct.pack("<I", 2)

        with boot(qemu, firmware) as request:
            assert request(12) == b"\x01\x01"
            for package in (healthy, initial[:4] + bytes([initial[4] ^ 1]) + initial[5:]):
                with check(nrios.DeviceStatus, "signed deployment"):
                    request(3, package)
            request(3, initial)
            with unittest.TestCase().assertRaises(nrios.DeviceStatus) as blocked:
                request(35, struct.pack("<IH", 1, 0))
            assert blocked.exception.status == 13
            assert struct.unpack("<iBI", request(5, first)) == (102, 1, 101)
            assert request(3, updated) == request(3, updated)
            for package in (initial, conflicting):
                with check(nrios.DeviceStatus, "rollback"):
                    request(3, package)
            for operation, payload in ((4, first), (7, b""), (8, b""), (14, b""), (16, b""),
                                       (22, b""), (24, b""), (26, b"")):
                with check(nrios.DeviceStatus, "signed deployment"):
                    request(operation, payload)
            request(3, spinning)
            probes = (
                ("li t0, 0x80000000\nlw a0, 0(t0)", 5, 0x80000000),
                ("li t0, 0x1000\nlw a0, 0(t0)", 5, 0x1000),
                ("li t0, 0x10000000\nlbu a0, 0(t0)", 5, 0x10000000),
                ("li t0, 0xd0000000\nsw zero, 0(t0)", 7, 0xd0000000),
                ("auipc t0, 0\nsw zero, 0(t0)", 7, None),
                ("addi sp, sp, -16\njalr zero, 0(sp)", 1, None),
                ("li t0, 2048\nadd t0, t0, sp\nlw a0, -4(t0)", 5, None),
                ("wfi", 2, None),
            )
            for version, (instruction, cause, address) in enumerate(probes, start=3):
                source = work / "probe.S"
                source.write_text(f".text\n.global nrios_app_main\nnrios_app_main:\n{instruction}\nret\n")
                probe_body = app(work, "Probe", 1, version, source, "UNUSED")
                request(3, signed(probe_body))
                if version == 3:
                    request(10, second)
                with check(nrios.DeviceStatus, "faulted"):
                    request(5, first)
                reply = request(9)
                assert reply[1] == 1
                states = {values[0]: values for values in TASK.iter_unpack(reply[2:])}
                assert states[1][1] == 3 and states[1][3] == cause, states
                if address is not None:
                    assert states[1][5] == address, states
            deadline = time.monotonic() + 4
            while True:
                peer = next(task for task in TASK.iter_unpack(request(9)[2:]) if task[0] == 2)
                if peer[1] == 5:
                    assert peer[6:9] == (64, 1, 606), peer
                    break
                assert time.monotonic() < deadline, peer
            with check(nrios.DeviceStatus, "faulted"):
                request(5, first)
            location = request(28)
            assert location[:12] == struct.pack("<II", 1, version) + nrios.crc(probe_body[48:])
            # Repeat the existing stack-execution denial with the peer stopped
            # to exercise reporting a trap with a PC outside the code image.
            source.write_text(f".text\n.global nrios_app_main\nnrios_app_main:\n{probes[5][0]}\nret\n")
            request(3, signed(app(work, "Probe", 1, version + 1, source, "UNUSED")))
            with check(nrios.DeviceStatus, "faulted"):
                request(5, first)
            assert struct.unpack("<IBI", request(20))[:2] == (1, 4)
            assert request(28) == b""

        with boot(qemu, firmware, cpu="rv32,pmp=false") as request:
            assert request(12) == b"\x01\x00"
            request(3, initial)
            assert request(2)[0] == 1
            for operation in (5, 10):
                with check(nrios.DeviceStatus, "required memory isolation"):
                    request(operation, first)
            assert request(9) == b"\0\0"
    print("RP2350 RISC-V signed profile: Ed25519, rollback policy, PMP access faults, peer scheduling and fail-closed boot passed")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--firmware", type=Path, default=ROOT / "build/rp2350/nrios-rv-virt.elf")
    parser.add_argument("--verify-signed", action="store_true", help="Build and test the signed PMP profile")
    args = parser.parse_args()
    if args.verify_signed:
        verify_signed(args.qemu)
    else:
        with tempfile.TemporaryDirectory() as work, boot(args.qemu, args.firmware) as request:
            exercise(request, Path(work))
        print("RP2350 RISC-V ABI on QEMU virt: native lifecycle, two-task dispatch, illegal instruction and timer recovery passed")
