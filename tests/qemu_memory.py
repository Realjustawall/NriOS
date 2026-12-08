#!/usr/bin/env python3
"""Measure stack writes in the ESP32-C3/C6 release firmware under QEMU."""

import argparse
from pathlib import Path
import subprocess
import tempfile

import qemu_lifecycle
import qemu_scheduler
import qemu_security


class StackProbe:
    def __init__(self, elf, gdb, nm, *, xtensa=False):
        self.elf = elf
        self.gdb = gdb
        symbols = {}
        listing = subprocess.check_output([nm, "-S", "--demangle", str(elf)], text=True)
        for line in listing.splitlines():
            fields = line.split()
            if len(fields) == 4:
                address, size, kind, name = fields
                if kind == "b" and name.endswith("::shared::STACKS"):
                    name = "app_stacks"
                symbols[name] = (int(address, 16), int(size, 16))
        if xtensa:
            self.entry = symbols["nrios_main"][0]
            self.kernel_top = symbols["__stack_top"][0]
            self.kernel_bottom = symbols["__bss_end"][0]
            self.paint_bottom = self.kernel_bottom
            self.sp_register = "$a1"
        else:
            self.entry = symbols["_start_rust"][0]
            self.kernel_top = symbols["_stack_start"][0]
            self.kernel_bottom = symbols["_stack_end"][0]
            self.paint_bottom = symbols["__stack_chk_guard"][0] + 4
            self.sp_register = "$sp"
        self.app_bottom, self.app_bytes = symbols["app_stacks"]
        assert self.kernel_bottom <= self.paint_bottom < self.kernel_top
        assert self.app_bytes == 4096 and self.app_bottom + self.app_bytes <= self.kernel_bottom
        self.samples = []

    def debug(self, port, *commands):
        argv = [self.gdb, "-nx", "-batch", str(self.elf)]
        for command in (
            "set tcp auto-retry on",
            "set tcp connect-timeout 5",
            f"target remote 127.0.0.1:{port}",
            *commands,
            "detach",
        ):
            argv.extend(("-ex", command))
        result = subprocess.run(argv, capture_output=True, text=True, timeout=25)
        if result.returncode:
            raise RuntimeError(result.stdout + result.stderr)
        return result.stdout

    def paint(self, port):
        # Stop just after assembly sets SP, before the kernel uses the stack.
        self.port = port
        report = self.debug(
            port,
            f"hbreak *{self.entry:#x}",
            "continue",
            f"python pc = int(gdb.parse_and_eval('$pc')); sp = int(gdb.parse_and_eval('{self.sp_register}')); "
            f"assert pc == {self.entry} and {self.paint_bottom} < sp <= {self.kernel_top}; "
            f"gdb.selected_inferior().write_memory({self.paint_bottom}, "
            f"bytes([165]) * (sp - {self.paint_bottom})); print('NRIOS_SP', sp)",
            "delete breakpoints",
        )
        sp, = [line.split()[1] for line in report.splitlines() if line.startswith("NRIOS_SP ")]
        self.paint_top = int(sp)

    def capture(self):
        with tempfile.TemporaryDirectory(prefix="nrios-stacks-") as directory:
            kernel = Path(directory) / "kernel"
            apps = Path(directory) / "apps"
            self.debug(
                self.port,
                f"dump binary memory {kernel} {self.paint_bottom:#x} {self.paint_top:#x}",
                f"dump binary memory {apps} {self.app_bottom:#x} {self.app_bottom + self.app_bytes:#x}",
            )
            kernel_bytes = kernel.read_bytes()
            app_bytes = apps.read_bytes()
        assert len(kernel_bytes) == self.paint_top - self.paint_bottom
        assert len(app_bytes) == self.app_bytes
        # Native dispatch zeroes each slot on start. A nonzero byte marks a
        # write in the current invocation, not an earlier occupant of the slot.
        slot_size = self.app_bytes // 2
        first = written_depth(app_bytes[:slot_size], 0)
        second = written_depth(app_bytes[slot_size:], 0)
        kernel_depth = self.kernel_top - self.paint_top + written_depth(kernel_bytes, 165)
        self.samples.append((kernel_depth, first, second))

    def run(self, qemu, image, model, packages):
        qemu_lifecycle.test(qemu, image, model, packages, stack_probe=self)
        lifecycle = tuple(map(max, zip(*self.samples, strict=True)))
        self.samples.clear()
        qemu_scheduler.run(qemu, image, model, stack_probe=self)
        scheduler, = self.samples
        capacity = self.kernel_top - self.kernel_bottom
        assert 1024 <= lifecycle[0] < capacity, lifecycle
        assert 1024 <= scheduler[0] < capacity, scheduler
        assert 160 <= scheduler[1] <= 512 and 96 <= scheduler[2] <= 512, scheduler
        self.print_capacity(model, capacity)
        print(f"  Lifecycle and modules: {lifecycle[0]}, {lifecycle[1]}, {lifecycle[2]}")
        print(f"  Scheduler and recovery: {scheduler[0]}, {scheduler[1]}, {scheduler[2]}")

    def run_signed(self, qemu, image, model, key):
        with tempfile.TemporaryDirectory(prefix="qemu-signed-memory-") as directory:
            qemu_security.test(qemu, Path(directory), image, key, model, stack_probe=self)
        kernel, first, second = map(max, zip(*self.samples, strict=True))
        capacity = self.kernel_top - self.kernel_bottom
        assert 1024 <= kernel < capacity and first > 0 and second == 0, (kernel, first, second)
        self.print_capacity(model, capacity)
        print(f"  Signed install, verification and reboot: {kernel}, {first}, {second}")

    def print_capacity(self, model, kernel_capacity):
        slot_capacity = self.app_bytes // 2
        print(f"{model} stack depths in bytes (kernel/{kernel_capacity}, each app slot/{slot_capacity})")


def written_depth(data, marker):
    untouched = next((index for index, value in enumerate(data) if value != marker), len(data))
    return len(data) - untouched


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--elf", type=Path, required=True, help="matching, unstripped release ELF")
    parser.add_argument("--image", type=Path, required=True, help="merged flash image made from that ELF")
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--apps", type=Path, help="development app fixture directory")
    parser.add_argument("--key", type=Path, help="test private key matching a signed firmware image")
    parser.add_argument("--qemu", default="qemu-system-esp-riscv32")
    parser.add_argument("--gdb", default="gdb-multiarch")
    parser.add_argument("--nm", default="llvm-nm")
    args = parser.parse_args()
    probe = StackProbe(args.elf, args.gdb, args.nm)
    if args.key:
        probe.run_signed(args.qemu, args.image, args.model, args.key)
    else:
        packages = args.apps or qemu_lifecycle.ROOT / (
            "build/apps-c6" if args.model == "esp32c6" else "build/apps"
        )
        probe.run(args.qemu, args.image, args.model, packages)
