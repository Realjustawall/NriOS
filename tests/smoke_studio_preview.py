#!/usr/bin/env python3
"""Verify the archive manifest, launch from another cwd, and run in a local emulator."""
import argparse
import hashlib
import json
from pathlib import Path, PurePosixPath
import struct
import subprocess
import tempfile
import zipfile

from qemu_scheduler import boot, nrios

PREFIX = "NriOS-Studio-preview"


def exercise(args):
    with tempfile.TemporaryDirectory(prefix="studio-preview-") as directory:
        work = Path(directory).resolve()
        root = work / PREFIX
        with zipfile.ZipFile(args.archive) as archive:
            names = archive.namelist()
            assert len(names) == len(set(names)) and archive.testzip() is None
            checksums = {}
            for line in archive.read(f"{PREFIX}/SHA256SUMS").decode().splitlines():
                digest, name = line.split("  ", 1)
                assert name not in checksums and len(digest) == 64
                checksums[name] = digest
            assert set(names) == {f"{PREFIX}/{name}" for name in {*checksums, "SHA256SUMS"}}
            for entry in archive.infolist():
                parts = PurePosixPath(entry.filename)
                assert not parts.is_absolute() and parts.parts[0] == PREFIX and ".." not in parts.parts
                path = work.joinpath(*parts.parts)
                path.parent.mkdir(parents=True, exist_ok=True)
                payload = archive.read(entry)
                name = str(parts.relative_to(PREFIX))
                if name in checksums:
                    assert hashlib.sha256(payload).hexdigest() == checksums[name], name
                path.write_bytes(payload)
                path.chmod(0o755 if entry.external_attr >> 16 & 0o111 else 0o644)

        manifest = json.loads((root / "PREVIEW.json").read_text())
        assert manifest["platform"] == "linux-x64", "This smoke runner executes the Linux package"
        studio = root / manifest["entry_point"]

        def launch(*options):
            return subprocess.check_output([studio, *options], cwd=work, text=True).strip()

        assert "NriOS Studio" in launch("--version")
        assert Path(launch("--workspace-root")) == root
        # The CLI resolves build paths from its workspace, even with an unrelated cwd.
        source = root / "examples/studio-preview/nrios-project.json"
        archive_path = work / "sample.nrproj"
        new = work / "Imported native project"
        launch("--export-project", str(source), str(archive_path))
        imported = launch("--import-project", str(archive_path), str(new))
        assert Path(imported) == new / "nrios-project.json"
        for model, target in [("esp32c3", "1"), ("esp32c6", "5")]:
            original = root / "build" / f"nrios-{model}.bin"
            assert checksums[str(original.relative_to(root))] in launch("--plan-install", target, str(original))
            payload = Path(launch("--build-project", target, imported)).read_bytes()
            assert payload[:6] == b"NRA1" + struct.pack("<H", int(target))
            flash = work / f"{model}-sim.bin"
            flash.write_bytes(original.read_bytes())
            with boot(args.qemu, flash, model) as port:
                endpoint = argparse.Namespace(port=None, emulator_port=port, timeout=5.0)
                with nrios.connection(endpoint) as stream:
                    nrios.transact(stream, 3, payload, 5, sequence=20)
                    response = nrios.transact(stream, 5, struct.pack("<I", 61), 5, sequence=21)
                    assert struct.unpack_from("<iBI", response)[1:] == (1, 701), response
            print(f"PASS {model}: package, relocated CLI, source round-trip, image preview and native app run")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("archive", type=Path)
    parser.add_argument("--qemu", default="qemu-system-riscv32")
    exercise(parser.parse_args())
