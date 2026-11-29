#!/usr/bin/env python3
"""Check the recorder's RAM against a budget, from the linker map.

The recorder's RAM is the .backstep section (its working state, cleared at
start-up) and the .noinit_backstep section (the flight recorder's rings,
store and state, which survive a reset; ADR 0016). This script reads their
sizes from a GNU ld map file (-Wl,-Map=...), prints them, and fails if
their sum exceeds the budget. With --elf it also names the largest
objects in them (static ones too, from the symbol table).

Usage: ram-budget.py <firmware.map> --budget BYTES [--elf firmware.elf]
       [--sections .backstep,.noinit_backstep]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
from pathlib import Path

DEFAULT_SECTIONS = (".backstep", ".noinit_backstep")


def output_sections(map_text: str) -> dict[str, tuple[int, int]]:
    """{name: (address, size)} of the output sections in a GNU ld map. A
    long name stands alone on its line, the address and size on the next."""
    sections: dict[str, tuple[int, int]] = {}
    lines = map_text.splitlines()
    try:
        start = next(i for i, l in enumerate(lines) if l.startswith("Linker script and memory map"))
    except StopIteration:
        raise ValueError("not a GNU ld map file (no memory map)") from None
    for i in range(start, len(lines)):
        line = lines[i]
        m = re.match(r"^(\.\S+)(?:\s+(0x[0-9a-f]+)\s+(0x[0-9a-f]+))?", line)
        if not m or line[0].isspace():
            continue
        if m.group(2) is None:
            nxt = re.match(r"^\s+(0x[0-9a-f]+)\s+(0x[0-9a-f]+)", lines[i + 1] if i + 1 < len(lines) else "")
            if not nxt:
                continue
            address, size = nxt.group(1), nxt.group(2)
        else:
            address, size = m.group(2), m.group(3)
        sections[m.group(1)] = (int(address, 16), int(size, 16))
    return sections


def largest_objects(elf: Path, ranges: list[tuple[int, int]], count: int = 8) -> list[tuple[int, str]]:
    out = subprocess.run(["arm-none-eabi-nm", "-S", "--size-sort", "--defined-only", str(elf)],
                         capture_output=True, text=True, check=True).stdout
    objects = []
    for line in out.splitlines():
        p = line.split()
        if len(p) == 4 and p[2].lower() in "bd":
            address, size = int(p[0], 16), int(p[1], 16)
            if any(a <= address < a + n for a, n in ranges):
                objects.append((size, p[3]))
    return sorted(objects, reverse=True)[:count]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("map", type=Path)
    ap.add_argument("--budget", type=int, required=True, help="bytes")
    ap.add_argument("--elf", type=Path, help="name the largest objects")
    ap.add_argument("--sections", default=",".join(DEFAULT_SECTIONS))
    args = ap.parse_args()
    try:
        sections = output_sections(args.map.read_text())
    except (OSError, ValueError) as e:
        print(f"ram-budget: {args.map}: {e}")
        return 1
    names = [n for n in args.sections.split(",") if n]
    total = 0
    for name in names:
        address, size = sections.get(name, (0, 0))
        total += size
        print(f"  {name:<18} {size:>8} bytes" + (f" at {address:#010x}" if size else " (absent)"))
    if args.elf:
        ranges = [sections[n] for n in names if n in sections]
        for size, symbol in largest_objects(args.elf, ranges):
            print(f"      {size:>8}  {symbol}")
    ok = total <= args.budget
    print(f"ram-budget: {'PASS' if ok else 'FAIL'} the recorder uses {total} bytes of RAM, "
          f"budget {args.budget}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
