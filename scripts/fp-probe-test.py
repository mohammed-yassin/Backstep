#!/usr/bin/env python3
"""Check the floating-point probe (M7): QEMU and the emulator give the
results in firmware/common/fp_probe_expected.txt, line for line.

The probe (firmware/common/fp_probe.c) runs 1,600 arithmetic and
conversion cases (VADD, VMUL, VDIV, VFMA, VSQRT, the VCVT forms, in three
or four FPSCR settings, on zeros, infinities, NaNs, a denormal, the
largest normal) and 10 behaviours the architecture leaves open. The
expected file is QEMU's output; the NUCLEO-F411RE image prints the same
lines on the board, and scripts/hil/m7_nucleo_f411re.py compares them with
this file. So a difference the board shows is a difference between the
chip and the emulator.

  fp-probe-test.py --emu-trace <backstep-emu-trace> --elf <fp_probe_test.elf>
                   [--update]   (rewrite the expected file from QEMU)

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import difflib
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
EXPECTED = ROOT / "firmware/common/fp_probe_expected.txt"


def run_qemu(elf: Path, cwd: Path) -> str:
    subprocess.run(["qemu-system-arm", "-machine", "mps2-an386", "-nographic", "-monitor", "none",
                    "-serial", "null", "-semihosting-config", "enable=on,target=native",
                    "-kernel", str(elf)], cwd=cwd, check=True, timeout=120,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return (cwd / "fp_probe.txt").read_text()


def run_emu(emu: str, elf: Path, cwd: Path) -> str:
    subprocess.run([emu, str(elf), "20000000"], cwd=cwd, check=True, timeout=300,
                   stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    return (cwd / "fp_probe.txt").read_text()


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--emu-trace", required=True, help="the backstep-emu-trace binary")
    ap.add_argument("--elf", required=True, help="firmware/build/qemu-mps2-an386/fp_probe_test.elf")
    ap.add_argument("--update", action="store_true", help="rewrite the expected file from QEMU")
    args = ap.parse_args()
    elf = Path(args.elf).resolve()
    emu = str(Path(args.emu_trace).resolve())
    with tempfile.TemporaryDirectory() as tmp:
        qdir, edir = Path(tmp) / "qemu", Path(tmp) / "emu"
        qdir.mkdir()
        edir.mkdir()
        qemu = run_qemu(elf, qdir)
        emulated = run_emu(emu, elf, edir)
    if args.update:
        EXPECTED.write_text(qemu)
        print(f"fp-probe-test: wrote {EXPECTED.relative_to(ROOT)} ({len(qemu.splitlines())} lines)")
    expected = EXPECTED.read_text()
    ok = True
    for name, text in (("QEMU", qemu), ("the emulator", emulated)):
        if text == expected:
            fp = sum(l.startswith("FP ") for l in text.splitlines())
            fpx = sum(l.startswith("FPX ") for l in text.splitlines())
            print(f"fp-probe-test: {name}: {fp} results and {fpx} behaviours equal the expected file")
        else:
            ok = False
            print(f"fp-probe-test: {name} differs from {EXPECTED.relative_to(ROOT)}:")
            diff = difflib.unified_diff(expected.splitlines(), text.splitlines(), "expected", name, n=0,
                                        lineterm="")
            for i, line in enumerate(diff):
                if i == 60:
                    print("  ...")
                    break
                print(f"  {line}")
    print(f"fp-probe-test: {'PASS' if ok else 'FAIL'}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
