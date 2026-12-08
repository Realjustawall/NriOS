#!/usr/bin/env python3
"""Package one platform's tested Studio executable, committed source and ESP examples."""
import argparse
import hashlib
import io
import json
from pathlib import Path, PurePosixPath
import stat
import subprocess
import zipfile

ROOT = Path(__file__).resolve().parents[1]
SUFFIX = {"linux-x64": "nrios-studio", "windows-x64": "nrios-studio.exe"}


def validate_binary(data, platform):
    if platform == "linux-x64":
        if data[:6] != b"\x7fELF\x02\x01" or int.from_bytes(data[18:20], "little") != 0x3e:
            raise ValueError("Expected a Linux x64 ELF executable")
    elif data[:2] == b"MZ" and len(data) >= 64:
        offset = int.from_bytes(data[60:64], "little")
        if data[offset:offset + 6] != b"PE\0\0\x64\x86" or data[offset + 24:offset + 26] != b"\x0b\x02":
            raise ValueError("Expected a Windows x64 PE32+ executable")
    else:
        raise ValueError("Expected a Windows PE executable")


def add(output, hashes, name, data, executable=False):
    item = zipfile.ZipInfo(f"NriOS-Studio-preview/{name}")
    item.create_system = 3
    item.external_attr = (stat.S_IFREG | (0o755 if executable else 0o644)) << 16
    item.compress_type = zipfile.ZIP_DEFLATED
    output.writestr(item, data)
    hashes[name] = hashlib.sha256(data).hexdigest()


def package(args):
    # The tracked tree is the source of truth; build outputs are named inputs.
    status = subprocess.check_output(["git", "status", "--porcelain"], cwd=ROOT, text=True)
    if status:
        raise ValueError("Commit intended source changes before packaging a preview")
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    tracked = subprocess.check_output(["git", "archive", "--format=zip", revision], cwd=ROOT)
    binary = args.executable.read_bytes()
    validate_binary(binary, args.platform)
    images = {}
    for model in ("esp32c3", "esp32c6"):
        name = f"build/nrios-{model}.bin"
        path = ROOT / name
        image = path.read_bytes()
        if len(image) != 4 * 1024 * 1024:
            raise ValueError(f"{name} is not a full 4 MiB merged image")
        images[name] = image
    names = set()
    hashes = {}
    with zipfile.ZipFile(io.BytesIO(tracked)) as tree:
        files = [entry for entry in tree.infolist() if not entry.is_dir()]
        for entry in files:
            parts = PurePosixPath(entry.filename)
            if (parts.is_absolute() or any(piece in (".git", "..", ".env") for piece in parts.parts)
                or parts.suffix.lower() in (".pem", ".key", ".pfx", ".p12")
                or stat.S_ISLNK(entry.external_attr >> 16)
                or entry.filename.startswith(("build/", "target/"))):
                raise ValueError(f"Unexpected tracked release input: {entry.filename}")
            if entry.filename in names:
                raise ValueError(f"Duplicate tracked path: {entry.filename}")
            names.add(entry.filename)
        new_names = {*images, SUFFIX[args.platform], "PREVIEW.json", "SHA256SUMS"}
        if names & new_names:
            raise ValueError("Tracked source overlaps release output")
        # No overwrite; a named artifact always corresponds to its manifest.
        with zipfile.ZipFile(args.output, "x", compression=zipfile.ZIP_DEFLATED) as output:
            for entry in files:
                add(output, hashes, entry.filename, tree.read(entry), bool(entry.external_attr >> 16 & 0o111))
            add(output, hashes, SUFFIX[args.platform], binary, True)
            for name, image in sorted(images.items()):
                add(output, hashes, name, image)
            manifest = {
                "format": 1, "type": "developer-preview", "platform": args.platform,
                "source_commit": revision, "entry_point": SUFFIX[args.platform],
                "firmware_images": sorted(images),
            }
            add(output, hashes, "PREVIEW.json", (json.dumps(manifest, indent=2) + "\n").encode())
            sums = "".join(f"{digest}  {name}\n" for name, digest in sorted(hashes.items()))
            add(output, {}, "SHA256SUMS", sums.encode())
    print(f"{args.output} · {args.output.stat().st_size} bytes · {revision}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--platform", required=True, choices=SUFFIX)
    parser.add_argument("--executable", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    try:
        package(args)
    except (ValueError, OSError) as exc:
        parser.exit(1, f"{exc}\n")
