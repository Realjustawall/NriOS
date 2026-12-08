#!/usr/bin/env python3
"""Emit the shared SSD1306 glyphs as a C table."""
import argparse
import re
from pathlib import Path


parser = argparse.ArgumentParser(description=__doc__)
parser.add_argument("source", type=Path)
parser.add_argument("output", type=Path)
parser.add_argument("--progmem", action="store_true", help="put the table in AVR flash")
args = parser.parse_args()
glyphs = re.findall(r"^\s*\[([^\[\]]+)\],\s*// U\+([0-9A-F]{4})\s*$",
                    args.source.read_text(), re.MULTILINE)
if [int(code, 16) for _, code in glyphs] != list(range(32, 127)):
    raise SystemExit("Expected the 95 printable ASCII glyphs in order")
rows = []
for columns, _ in glyphs:
    values = [value.strip() for value in columns.split(",")]
    if len(values) != 8 or any(not re.fullmatch(r"0x[0-9a-fA-F]{2}", value) for value in values):
        raise SystemExit("Expected eight byte-sized columns per glyph")
    rows.append("    {" + ", ".join(values) + "},\n")
storage = " PROGMEM" if args.progmem else ""
args.output.write_text(
    "/* Generated from ports/common/font8x8.rs. */\n"
    f"static const uint8_t ssd1306_font[95][8]{storage} = {{\n"
    + "".join(rows) + "};\n"
)
