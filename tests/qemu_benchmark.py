#!/usr/bin/env python3
"""Measure reproducible UART round trips on a disposable QEMU flash image."""
import argparse
from contextlib import redirect_stdout
import json
from pathlib import Path
import shutil
import statistics
import struct
import subprocess
import sys
import tempfile
import time

from qemu_scheduler import ROOT, boot, nrios


def benchmark(args):
    with tempfile.TemporaryDirectory(prefix="nrios-bench-") as directory:
        flash = Path(directory) / "flash.bin"
        shutil.copyfile(args.image, flash)
        package = args.package.read_bytes()
        app_id = struct.unpack_from("<I", package, 8)[0]
        app = struct.pack("<I", app_id)
        started = time.perf_counter_ns()
        with redirect_stdout(sys.stderr), boot(args.qemu, flash, args.model, instruction_timing=True) as port:
            launch_ms = (time.perf_counter_ns() - started) / 1e6
            endpoint = argparse.Namespace(port=None, emulator_port=port, timeout=3.0)
            samples = {key: [] for key in ("info", "install", "run", "remove")}
            with nrios.connection(endpoint) as fd:
                for index in range(args.samples + 2):
                    for key, op, payload in (
                        ("info", 1, b""), ("install", 3, package), ("run", 5, app), ("remove", 4, app),
                    ):
                        before = time.perf_counter_ns()
                        result = nrios.transact(fd, op, payload, endpoint.timeout)
                        elapsed = (time.perf_counter_ns() - before) / 1e6
                        if key == "run":
                            assert struct.unpack_from("<i", result)[0] == 102
                        if index >= 2:
                            samples[key].append(elapsed)
    return {
        "model": args.model,
        "simulator": subprocess.check_output([args.qemu, "--version"], text=True).splitlines()[0],
        "scope": "Host-observed QEMU TCP UART latency; not hardware cycle counts.",
        "simulator_launch_to_first_probe_ms": round(launch_ms, 3),
        "sample_count": args.samples,
        "firmware_image_bytes": args.image.stat().st_size,
        "native_package_bytes": len(package),
        "round_trip": {
            name: {"median_ms": round(statistics.median(values), 3),
                   "min_ms": round(min(values), 3), "max_ms": round(max(values), 3)}
            for name, values in samples.items()
        },
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--model", default="esp32c3", choices=["esp32c3", "esp32c6"])
    parser.add_argument("--image", type=Path, default=ROOT / "build/nrios-esp32c3.bin")
    parser.add_argument("--package", type=Path, default=ROOT / "build/apps/counter.nra")
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    parser.add_argument("--samples", type=int, default=20)
    args = parser.parse_args()
    if not 3 <= args.samples <= 100:
        parser.error("--samples must be between 3 and 100")
    print(json.dumps(benchmark(args), indent=2))
