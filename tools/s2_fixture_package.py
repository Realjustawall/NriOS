#!/usr/bin/env python3
"""Offline ESP32-S2 CALL0 fixture ELF checks. Does not produce deployable NRA1."""
import argparse
from pathlib import Path
import struct
import subprocess
import tempfile
import zlib

ARCH = 13
FIXTURE_ABI = 0x8001
MAX_CODE = 2048
STACK = 256
HEADER = struct.Struct("<4sHHIIHHHHII")
MAX_ELF = 4 * 1024 * 1024
ROOT = Path(__file__).resolve().parents[1]
FLAGS = ["-mabi=call0", "-mno-longcalls", "-nostdlib", "-ffreestanding", "-fno-builtin",
         "-fno-use-linker-plugin", "-falign-functions=4", "-ffunction-sections",
         "-fdata-sections", "-Os", "-Wall", "-Wextra", "-Werror"]


def unpack(fmt, data, offset):
    if offset < 0 or offset + struct.calcsize(fmt) > len(data):
        raise ValueError("truncated ELF")
    return struct.unpack_from(fmt, data, offset)


def elf_parts(data, expected_kind):
    if len(data) < 52 or len(data) > MAX_ELF or data[:7] != b"\x7fELF\x01\x01\x01":
        raise ValueError("expected a bounded ELF32 little-endian file")
    kind, machine, revision, entry, phoff, shoff, flags, ehsize, phsize, phnum, shsize, shnum, _ = unpack(
        "<HHIIIIIHHHHHH", data, 16)
    if (kind, machine, revision, ehsize, shsize) != (expected_kind, 94, 1, 52, 40):
        raise ValueError("wrong Xtensa ELF kind, CPU or format")
    if flags & ~0x300 or not 1 <= shnum <= 256:
        raise ValueError("unsupported Xtensa ELF flags or section count")
    sections = [unpack("<10I", data, shoff + i * shsize) for i in range(shnum)]
    for _, section_type, _, _, offset, size, *_ in sections:
        if section_type != 8 and (offset > len(data) or size > len(data) - offset):
            raise ValueError("section data is out of file")
    return entry, phoff, phsize, phnum, sections


def check_relocatable(data):
    _, _, _, _, sections = elf_parts(data, 1)
    for _, kind, _, _, offset, size, _, target, _, entry_size in sections:
        if kind not in (4, 9):
            continue
        if not 0 < target < len(sections):
            raise ValueError("invalid relocation target section")
        if not sections[target][2] & 2:
            continue  # Non-allocated debug and Xtensa linker metadata.
        expected = 12 if kind == 4 else 8
        if entry_size != expected or size % expected:
            raise ValueError("malformed code relocations")
        for where in range(offset, offset + size, expected):
            info = unpack("<I", data, where + 4)[0]
            if info & 0xFF not in (14, 20):  # R_XTENSA_32_PCREL, R_XTENSA_SLOT0_OP
                raise ValueError("non-PC-relative Xtensa relocation in allocated app code")


def fixture_text(data):
    entry, phoff, phsize, phnum, sections = elf_parts(data, 2)
    if (phsize, phnum) != (32, 1):
        raise ValueError("expected a single loadable app segment")
    kind, offset, virtual, physical, size, mem, flags, _ = unpack("<8I", data, phoff)
    if kind != 1 or virtual != 0 or physical != 0 or size != mem or flags != 5:
        raise ValueError("expected a read-execute relocatable code extent linked at zero")
    if offset > len(data) or size > len(data) - offset or not 4 <= size <= MAX_CODE or size % 4:
        raise ValueError("invalid app code size")
    if entry % 4 or entry >= size:
        raise ValueError("entry outside aligned application code")
    load_sections = [
        (section_type, bits, addr, start, length)
        for _, section_type, bits, addr, start, length, *_ in sections
        if length and bits & 2
    ]
    if load_sections != [(1, 6, 0, offset, size)]:
        raise ValueError("app must contain exactly one allocated executable section")
    if any(fields[1] in (4, 9) and fields[5] for fields in sections):
        raise ValueError("linked application has residual relocations")
    return data[offset:offset+size], entry


def pack(data, app_id, version):
    if not 1 <= app_id <= 0xFFFFFFFF or not 1 <= version <= 0xFFFFFFFF:
        raise ValueError("nonzero fixture ID and version required")
    code, entry = fixture_text(data)
    header = HEADER.pack(b"S2F1", ARCH, FIXTURE_ABI, app_id, version, len(code),
                         entry, STACK, 0, zlib.crc32(code), 0)
    return header[:-4] + struct.pack("<I", zlib.crc32(header[:-4])) + code


def read_elf(path):
    with path.open("rb") as file:
        data = file.read(MAX_ELF + 1)
    if len(data) > MAX_ELF:
        raise ValueError(f"{path.name}: ELF too large")
    return data


def verify_toolchain(gcc):
    macros = subprocess.run(
        [gcc, "-mabi=call0", "-dM", "-E", "-x", "c", "-"], input=b"",
        capture_output=True, check=True,
    ).stdout.splitlines()
    required = {
        b"#define __XTENSA_CALL0_ABI__ 1", b"#define __XTENSA_EL__ 1",
        b"#define __XTENSA_MARCH_EARLIEST 270009", b"#define __XTENSA_SOFT_FLOAT__ 1",
    }
    if not required.issubset(macros) or b"#define __XTENSA_WINDOWED_ABI__ 1" in macros:
        raise ValueError("use the Espressif ESP32-S2 CALL0 cross toolchain for this fixture")


def compile_app(gcc, sources, work, app_id, version):
    """Compile and check the same objects that are linked; no prelinked input."""
    if not 1 <= len(sources) <= 8:
        raise ValueError("select one to eight local C, C++ or Assembly fixture sources")
    verify_toolchain(gcc)
    objects = []
    for index, source in enumerate(sources):
        source = source.resolve(strict=True)
        if (source.suffix not in (".c", ".cpp", ".cc", ".S")
                or not source.is_file() or source.stat().st_size > 512 * 1024):
            raise ValueError(f"{source.name}: not a supported bounded local build input")
        obj = work / f"unit-{index}.o"
        subprocess.run(
            [gcc, *FLAGS, f"-I{ROOT / 'sdk'}", "-g", "-c", str(source), "-o", str(obj)],
            cwd=ROOT, check=True,
        )
        check_relocatable(read_elf(obj))
        objects.append(str(obj))
    elf = work / "app.elf"
    linker = ROOT / "ports" / "esp32xtensa" / "app.ld"
    subprocess.run(
        [gcc, *FLAGS, f"-Wl,--gc-sections,--no-undefined,-T,{linker}", *objects,
         "-o", str(elf)], cwd=ROOT, check=True,
    )
    return pack(read_elf(elf), app_id, version), elf


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--gcc", required=True, help="xtensa-esp32s2-elf-gcc executable")
    parser.add_argument("--source", type=Path, action="append", required=True)
    parser.add_argument("--id", type=int, required=True)
    parser.add_argument("--version", type=int, required=True)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    try:
        if args.out.suffix != ".s2f":
            raise ValueError("fixture output must use .s2f, not a deployment package extension")
        with tempfile.TemporaryDirectory(prefix="nrios-s2-app-") as directory:
            data, _ = compile_app(args.gcc, args.source, Path(directory), args.id, args.version)
            with args.out.open("xb") as file:
                file.write(data)
    except (OSError, ValueError, subprocess.CalledProcessError) as error:
        parser.exit(1, f"ESP32-S2 native fixture package: {error}\n")
