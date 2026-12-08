#!/usr/bin/env python3
"""Check Cortex-M MPU enforcement and the RP2040 missing-MPU fallback."""

from argparse import ArgumentParser
import os
from pathlib import Path
import struct
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest

from rp2040_lifecycle import boot as boot_pico
from stm32_lifecycle import (
    BUILD, ROOT, boot, check_ecm_reply, check_run, check_scheduler, native_package, nrios, package, tasks,
)


def assembly(directory, body, *, arch=4, cpu="cortex-m3", port="stm32f100"):
    source, elf, raw = (directory / f"mpu-app.{extension}" for extension in ("s", "elf", "bin"))
    source.write_text(".syntax unified\n.thumb\n.section .text.nrios_app_main, \"ax\"\n"
                      ".thumb_func\n.global nrios_app_main\nnrios_app_main:\n" + body + "\n.ltorg\n")
    subprocess.run(["clang", "--target=arm-none-eabi", f"-mcpu={cpu}", "-mthumb", "-nostdlib",
                    "-fuse-ld=lld", f"-Wl,-T,ports/{port}/app.ld", source, "-o", elf],
                   cwd=ROOT, check=True)
    subprocess.run(["llvm-objcopy", "-O", "binary", "-j", ".text", elf, raw], check=True)
    return native_package(raw.read_bytes(), arch, 1, 1)


def verify_mpu(qemu, model="stm32vldiscovery"):
    if model == "mps2-an505":
        target = dict(arch=10, cpu="cortex-m33", port="rp2040")
        build = ROOT / "build/rp2350"
        uart = 0x50200000
        kernel = 0x10000000
    elif model == "olimex-stm32-h405":
        target = dict(arch=7, cpu="cortex-m4", port="rp2040")
        build = ROOT / "build/stm32f405"
        uart = 0x40011000
        kernel = 0x08000000
    else:
        target = dict(arch=4, cpu="cortex-m3", port="stm32f100")
        build = BUILD
        uart = 0x40013800
        kernel = 0x08000000
    image = build / "nrios-mpu-qemu.elf"

    def compile_app(directory, body):
        return assembly(directory, body, **target)

    assert_error = unittest.TestCase().assertRaisesRegex
    id1, id2 = struct.pack("<I", 1), struct.pack("<I", 2)
    with tempfile.TemporaryDirectory(prefix="mpu-app-", dir=build) as scratch:
        directory = Path(scratch)
        probe = compile_app(directory, "mrs r0, control\nbx lr")
        forbidden = [
            compile_app(directory, f"ldr r0, ={kernel:#x}\nldr r0, [r0]\nbx lr"),
            compile_app(directory, f"ldr r0, ={uart:#x}\nldr r0, [r0]\nbx lr"),
            compile_app(directory, "ldr r0, =0xe000e010\nldr r0, [r0]\nbx lr"),
            compile_app(directory, "mov r0, pc\nstr r1, [r0]\nbx lr"),
            compile_app(directory, "svc #0\nbx lr"),
            compile_app(directory, "sub sp, #8\nmovs r0, #0\nstr r0, [sp]\nmov r0, sp\nadds r0, #1\nbx r0"),
        ]
        if model == "mps2-an505":
            forbidden.extend([
                # Secure firmware stays Secure. The corresponding unprivileged
                # access cannot cross into the Non-secure execution environment.
                compile_app(directory, "ldr r0, =0x00200001\nbxns r0"),
                compile_app(directory, "ldr r0, =0x30000000\nmov sp, r0\nudf #0x42"),
                compile_app(directory, "ldr r0, =0x30008000\nmov sp, r0\nudf #0x42"),
            ])
        peer = package(directory, 2, 1, 202, **target)
    with boot(qemu, image, model=model) as request:
        assert request(12) == b"\x00\x01"
        request(3, probe)
        assert struct.unpack("<iB", request(5, id1)) == (3, 0)
        request(3, peer)
        for app in forbidden:
            request(3, app)
            with assert_error(ValueError, "faulted or exceeded"):
                request(5, id1)
            assert struct.unpack("<IBI", request(20))[:2] == (1, 1)
            check_run(request, 2, 202)
    with boot(qemu, image, model=model) as request:
        heartbeat = native_package(
            struct.pack("<6H", 0xB510, 0x4603, 0x4608, 0x212A, 0x4798, 0xE7FE),
            target["arch"], 2, 1,
        )
        request(3, heartbeat)
        started = tasks(request(10, id2), isolated=True)
        other_pc = started[2][3]
        with tempfile.TemporaryDirectory(prefix="mpu-peer-", dir=build) as scratch:
            reader = compile_app(Path(scratch), f"ldr r0, ={other_pc:#x}\nldr r0, [r0]\nbx lr")
        request(3, reader)
        request(10, id1)
        deadline = time.monotonic() + 2
        while True:
            state = tasks(request(9), isolated=True)
            if state[1][0] == 3 and state[2][6]:
                assert state[2][0] == 1 and state[2][7] == 42
                break
            assert time.monotonic() < deadline, state
            time.sleep(0.01)
        request(11, id2)
    with boot(qemu, image, model=model) as request:
        check_scheduler(request, target["arch"], peer, isolated=True)
    print(f"{target['cpu']} QEMU: unprivileged mode, MPU access denial, SVC validation, peer recovery and scheduling passed")


def verify_signed(qemu, model):
    m33 = model == "mps2-an505"
    assert_error = unittest.TestCase().assertRaisesRegex
    with tempfile.TemporaryDirectory(prefix="signed-mpu-") as scratch:
        path = Path(scratch)
        private, public = path / "test.pem", path / "public.pem"
        subprocess.run(["openssl", "genpkey", "-algorithm", "ED25519", "-out", private], check=True)
        subprocess.run(["openssl", "pkey", "-in", private, "-pubout", "-out", public], check=True)
        signer = [sys.executable, ROOT / "tools/signed-app.py"]
        public_hex = subprocess.check_output([*signer, "public-key", public], text=True).strip()
        target_dir = Path(os.environ.get("CARGO_TARGET_DIR", path / "target")).resolve()
        env = dict(os.environ, NRIOS_ED25519_PUBKEY_HEX=public_hex, CARGO_TARGET_DIR=str(target_dir),
                   NRIOS_SIGNED_OUTPUT_DIR=str(path))
        common = ["cargo", "build", "--locked", "--release"]
        if m33:
            subprocess.run(["ports/rp2350/build.sh", "--signed", public], cwd=ROOT, env=env, check=True)
            assert (path / "nrios-pico2-signed.uf2").stat().st_size > 512
            if picotool := os.environ.get("NRIOS_TEST_PICOTOOL"):
                subprocess.run([sys.executable, ROOT / "tests/rp2350_boot_image.py",
                                "--picotool", picotool, "--input", path / "nrios-pico2-signed.bin"],
                               cwd=ROOT, env=env, check=True)
            triple = "thumbv8m.main-none-eabi"
            binary = "nrios-rp2350"
            command = [*common, "--manifest-path", "ports/rp2350/Cargo.toml",
                       "--no-default-features", "--features", "mps2,protected-mpu,signed-apps"]
            package_args = dict(arch=10, cpu="cortex-m33", port="rp2040")
        else:
            subprocess.run(["ports/stm32f405/build.sh", "--signed", public], cwd=ROOT, env=env, check=True)
            assert (path / "nrios-signed-board.bin").stat().st_size > 512
            target_dir /= public_hex
            env["CARGO_TARGET_DIR"] = str(target_dir)
            triple = "thumbv7em-none-eabi"
            binary = "nrios-stm32f405"
            command = [*common, "-p", binary, "--features", "signed-apps,qemu-volatile"]
            package_args = dict(arch=7, cpu="cortex-m4", port="rp2040")
        subprocess.run([*command, "--target", triple], cwd=ROOT, env=env, check=True)
        elf = target_dir / triple / "release" / binary
        def signed(label, body):
            unsigned, envelope = path / f"{label}.nra", path / f"{label}.nrs"
            unsigned.write_bytes(body)
            subprocess.run([*signer, "sign", unsigned, private, envelope], check=True)
            return envelope.read_bytes()

        raw = package(path, 1, 1, 101, **package_args)
        first = signed("first", raw)
        release = signed("release", package(path, 1, 2, 202, **package_args))
        faulting = signed("fault", native_package(struct.pack("<HH", 0xDE42, 0xBF00), package_args["arch"], 2, 1))

        with boot(qemu, elf, model=model) as request:
            assert request(12) == b"\x01\x01"
            check_ecm_reply(request, model)
            for rejected in (raw, first[:4] + bytes([first[4] ^ 1]) + first[5:]):
                with assert_error(ValueError, "signed deployment"):
                    request(3, rejected)
            request(3, first)
            check_run(request, 1, 101)
            request(3, release)
            with assert_error(ValueError, "signed deployment"):
                request(4, struct.pack("<I", 1))
            with assert_error(ValueError, "rollback"):
                request(3, first)
            request(3, faulting)
            with assert_error(ValueError, "faulted or exceeded"):
                request(5, struct.pack("<I", 2))
            check_run(request, 1, 202)
    print(f"{package_args['cpu']} QEMU: combined Ed25519 verification, rollback control and MPU recovery passed")


def verify_m33_without_mpu(qemu):
    image = ROOT / "build/rp2350/nrios-mpu-qemu.elf"
    assert_error = unittest.TestCase().assertRaisesRegex
    with boot(qemu, image, model="mps2-an505", cpu="cortex-m33,has-mpu=off") as request:
        assert request(12) == b"\0\0"
        app = native_package(struct.pack("<HH", 0x2001, 0x4770), 10, 1, 1)
        request(3, app)
        for op in (5, 10):
            with assert_error(ValueError, "required memory isolation"):
                request(op, struct.pack("<I", 1))
        assert request(9) == b"\0\0"
        assert request(20) == b""
    print("Cortex-M33 QEMU: protected execution denied with the MPU disabled")


def verify_missing_mpu(args):
    with boot_pico(args) as endpoint, nrios.connection(endpoint) as fd:
        def request(op, body=b""):
            return nrios.transact(fd, op, body, endpoint.timeout)

        assert request(12) == b"\0\0"
        request(3, native_package(struct.pack("<HH", 0x2001, 0x4770), 6, 1, 1))
        assert_error = unittest.TestCase().assertRaisesRegex
        for op in (5, 10):
            with assert_error(ValueError, "required memory isolation"):
                request(op, struct.pack("<I", 1))
        assert request(9) == b"\0\0"
        assert request(20) == b""
    print("RP2040js: MPU profile rejected Run and Start on the model without MPU enforcement")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    parser.add_argument("--qemu", default="qemu-system-arm")
    parser.add_argument("--signed-f405", action="store_true", help="test combined signing and MPU on STM32F405")
    parser.add_argument("--signed-m33", action="store_true", help="test combined signing and MPU on Cortex-M33")
    parser.add_argument("--model", default="stm32vldiscovery", choices=["stm32vldiscovery", "olimex-stm32-h405", "mps2-an505"])
    parser.add_argument("--emulator", help="rp2040js ESM entry path")
    parser.add_argument("--bootrom", help="RP2040 B1 Boot ROM TypeScript file")
    args = parser.parse_args()
    if bool(args.emulator) != bool(args.bootrom):
        parser.error("--emulator and --bootrom must be supplied together")
    verify_mpu(args.qemu, args.model)
    if args.model == "mps2-an505":
        verify_m33_without_mpu(args.qemu)
    if args.signed_f405:
        verify_signed(args.qemu, "olimex-stm32-h405")
    if args.signed_m33:
        verify_signed(args.qemu, "mps2-an505")
    if args.emulator:
        verify_missing_mpu(SimpleNamespace(
            node="node", emulator=args.emulator, bootrom=args.bootrom, image="nrios-mpu-sim.bin",
        ))
