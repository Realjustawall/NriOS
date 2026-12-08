#!/usr/bin/env python3
"""Exercise the Rust Studio compiler and serial backend on AVR and Cortex-M fixtures."""

from argparse import ArgumentParser
from pathlib import Path
import os
import socket
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
BUILD = ROOT / "build"
ARM = Path(os.environ.get("NRIOS_QEMU_ARM", "qemu-system-arm"))


def run(argv, **kwargs):
    return subprocess.run(argv, cwd=ROOT, check=True, **kwargs)


def exercise(architecture, launch, env, cargo):
    with socket.socket() as reserve:
        reserve.bind(("127.0.0.1", 0))
        port = reserve.getsockname()[1]
    with tempfile.TemporaryFile() as logs:
        sim = subprocess.Popen(launch(port), cwd=ROOT, stdout=logs, stderr=logs, env=env)
        try:
            time.sleep(0.25)
            run([*cargo, "native_studio_secondary_target", "--", "--ignored", "--nocapture"],
                env={**env, "NRIOS_TEST_ARCH": str(architecture), "NRIOS_TEST_PORT": str(port)})
        except BaseException:
            logs.seek(0)
            print(logs.read().decode(errors="replace"))
            raise
        finally:
            if sim.poll() is None:
                sim.terminate()
                sim.wait(timeout=5)


def test(f405_only=False, an505_only=False, riscv_only=False, f405_modules=False, f100_modules=False):
    env = {**os.environ, "CARGO_PROFILE_RELEASE_LTO": "thin", "CARGO_PROFILE_RELEASE_CODEGEN_UNITS": "8"}
    cargo = ["cargo", "test", "--locked", "--release", "-p", "nrios-studio"]
    run([*cargo, "--no-run"], env=env)

    if riscv_only:
        qemu = os.environ.get("NRIOS_QEMU_RISCV", "qemu-system-riscv32")
        def rv_virt(port):
            return [qemu, "-M", "virt", "-m", "16M", "-smp", "1", "-bios", "none",
                    "-display", "none", "-monitor", "none", "-kernel", BUILD / "rp2350/nrios-rv-virt.elf",
                    "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on"]
        exercise(11, rv_virt, env, cargo)
        print("Studio compiled, packaged and ran Rust, C, C++ and Assembly for the RP2350 RISC-V ABI")
        return

    if an505_only:
        def an505(port):
            return [ARM, "-M", "mps2-an505", "-display", "none", "-monitor", "none",
                    "-kernel", BUILD / "rp2350/nrios-an505.elf",
                    "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on"]
        exercise(10, an505, env, cargo)
        print("Studio compiled, packaged and ran Rust, C, C++ and Assembly on the AN505 Cortex-M33 fixture")
        return

    if f405_only or f405_modules:
        image = "nrios-modules-qemu.elf" if f405_modules else "nrios-mpu-qemu.elf"
        def f405(port):
            return [ARM, "-M", "olimex-stm32-h405", "-display", "none", "-monitor", "none",
                    "-kernel", BUILD / "stm32f405" / image,
                    "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on"]
        exercise(7, f405, env, cargo)
        print("Studio compiled, packaged and ran Rust, C, C++ and Assembly on STM32F405")
        return
    if f100_modules:
        def f100(port):
            return [ARM, "-M", "stm32vldiscovery", "-display", "none", "-monitor", "none",
                    "-kernel", BUILD / "stm32f100/nrios-modules-qemu.elf",
                    "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off,nodelay=on"]
        exercise(4, f100, env, cargo)
        print("Studio exercised I²C discovery, diagnostics and native Rust, C, C++ and Assembly on STM32F100RB")
        return
    with tempfile.TemporaryDirectory(prefix="studio-secondary-", dir=BUILD) as directory:
        for index, model in enumerate(["atmega328p", "atmega2560"], start=2):
            def avr(port):
                return [BUILD / "avr/sim-nrios", BUILD / f"avr/{model}/nrios-sim.hex",
                        Path(directory) / f"{model}.bin", str(port), model]
            exercise(index, avr, env, cargo)
            exercise(index, avr, {**env, "NRIOS_SIM_AVR_LOCK_BITS": "fb",
                                  "NRIOS_TEST_AVR_FLASH_LOCKED": "1"}, cargo)

        def stm32(port):
            return [ARM, "-M", "stm32vldiscovery", "-display", "none", "-monitor", "none",
                    "-kernel", BUILD / "stm32f100/nrios-qemu.elf",
                    "-serial", f"tcp:127.0.0.1:{port},server=on,wait=off"]
        exercise(4, stm32, env, cargo)
    print("Studio compiled, packaged and ran native applications on both AVR models and Cortex-M3")


if __name__ == "__main__":
    parser = ArgumentParser(description=__doc__)
    profile = parser.add_mutually_exclusive_group()
    profile.add_argument("--f405-only", action="store_true", help="test the STM32F405 MPU profile")
    profile.add_argument("--f405-modules", action="store_true", help="test the STM32F405 module profile")
    profile.add_argument("--f100-modules", action="store_true", help="test the STM32F100RB module profile")
    profile.add_argument("--an505-only", action="store_true", help="test the RP2350 ARM ABI on the AN505 CPU fixture")
    profile.add_argument("--riscv-only", action="store_true", help="test the RP2350 RISC-V ABI on QEMU virt")
    args = parser.parse_args()
    test(args.f405_only, args.an505_only, args.riscv_only, args.f405_modules, args.f100_modules)
