#!/usr/bin/env python3
"""M7 hardware-in-the-loop test: the FPU of the NUCLEO-F411RE against the
emulator, and recordings of hard-float firmware replayed exactly.

Runs firmware/build/nucleo-f411re/record_irq_hw_fp.bin, the M4 interrupt
image built hard-float (the main code and two of the three interrupt
handlers do floating-point work). Before recording, the image runs the
floating-point probe (firmware/common/fp_probe.c) and prints one line per
case:

  FP <op> <mode> <i> <j> <result> <fpscr>   1,600 arithmetic and
                                            conversion cases: every
                                            rounding mode, flush-to-zero,
                                            default NaN, the flags
  FPX <name> <value>                        10 behaviours the architecture
                                            leaves open, or where the
                                            emulator follows QEMU

This script compares every line with firmware/common/fp_probe_expected.txt,
which is QEMU's output; CI checks that the emulator's output equals it
(scripts/fp-probe-test.py). Then it checks the 20 recordings and the crash
recording exactly as scripts/hil/m4_nucleo_f411re.py does, with the
hard-float ELF.

Steps
  1. Build:  make -C firmware ; (cd host && cargo build --release)
  2. Flash:  copy firmware/build/nucleo-f411re/record_irq_hw_fp.bin onto
             the NODE_F411RE USB drive (or use probe-rs download).
  3. Run:    python3 scripts/hil/m7_nucleo_f411re.py <serial-port>
  4. Press the black RESET button when asked (about two minutes); paste
     the report block.

A difference is a finding, not necessarily a fault of the board: each
differing line names the case, and the report says what QEMU (and so the
emulator) gives. docs/HARDWARE_VERIFICATION.md says what to do with one.

`--from-file <capture>` reads a saved console capture instead of a port
(scripts/qemu-nucleo-irq-smoke.py --fpu uses it with QEMU's netduinoplus2).

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import importlib.util
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
EXPECTED = ROOT / "firmware/common/fp_probe_expected.txt"

_spec = importlib.util.spec_from_file_location("m3_nucleo", HERE / "m3_nucleo_f411re.py")
m3 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(m3)  # type: ignore[union-attr]
_spec4 = importlib.util.spec_from_file_location("m4_nucleo", HERE / "m4_nucleo_f411re.py")
m4 = importlib.util.module_from_spec(_spec4)
_spec4.loader.exec_module(m4)  # type: ignore[union-attr]


def probe_lines(lines: list[str]) -> tuple[list[str] | None, int | None]:
    """The lines between FPPROBE BEGIN and FPPROBE END, and the count the
    board printed (None if the block is missing)."""
    try:
        begin = lines.index("FPPROBE BEGIN")
    except ValueError:
        return None, None
    for i in range(begin + 1, len(lines)):
        if lines[i].startswith("FPPROBE END"):
            try:
                count = int(lines[i].split()[2])
            except (IndexError, ValueError):
                count = None
            return lines[begin + 1:i], count
    return None, None


def key(line: str) -> str:
    """What a probe line is about: everything but the results."""
    parts = line.split()
    return " ".join(parts[:5]) if parts[:1] == ["FP"] else " ".join(parts[:2])


def compare(got: list[str], expected: list[str]) -> tuple[int, list[str], list[str]]:
    """(equal FP lines, differing or missing FP lines, FPX differences)."""
    want = {key(l): l for l in expected}
    have = {key(l): l for l in got}
    equal = 0
    fp_diff: list[str] = []
    fpx_diff: list[str] = []
    for k, line in want.items():
        target = fpx_diff if line.startswith("FPX ") else fp_diff
        if k not in have:
            target.append(f"{k}: missing (QEMU: {line.split(None, len(k.split()))[-1]})")
        elif have[k] != line:
            ours = have[k].split()[len(k.split()):]
            theirs = line.split()[len(k.split()):]
            target.append(f"{k}: board {' '.join(ours)}, QEMU {' '.join(theirs)}")
        elif not line.startswith("FPX "):
            equal += 1
    for k in have.keys() - want.keys():
        fp_diff.append(f"{k}: unexpected line")
    return equal, fp_diff, fpx_diff


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("port", nargs="?", help="serial port of the Nucleo's ST-LINK VCP")
    parser.add_argument("--from-file", help="read a saved console capture instead of a port")
    parser.add_argument("--backstep", default=str(ROOT / "host/target/release/backstep"))
    parser.add_argument("--elf", default=str(ROOT / "firmware/build/nucleo-f411re/record_irq_hw_fp.elf"))
    parser.add_argument("--expected", default=str(EXPECTED))
    parser.add_argument("--out-dir", default=".", help="where to save run-<n>.bsr")
    parser.add_argument("--timeout", type=float, default=600.0)
    parser.add_argument("--sources-overall", action="store_true",
                        help="require the three interrupt sources over all runs, not in each (QEMU)")
    args = parser.parse_args()
    if args.from_file:
        lines = [l.strip() for l in Path(args.from_file).read_text(errors="replace").splitlines()]
    elif args.port:
        m3.BANNER = m4.BANNER
        lines = m3.read_port(args.port, args.timeout)
    else:
        parser.error("give a serial port or --from-file")

    expected = [l.strip() for l in Path(args.expected).read_text().splitlines() if l.strip()]
    n_fp = sum(l.startswith("FP ") for l in expected)
    n_fpx = len(expected) - n_fp
    results: list[tuple[str, bool, str]] = []
    got, count = probe_lines(lines)
    details: list[str] = []
    if got is None:
        results.append(("floating-point probe received", False,
                        "no FPPROBE block: is record_irq_hw_fp.bin flashed?"))
    else:
        disabled = any(l.startswith("FPX fpu-disabled") for l in got)
        results.append(("floating-point probe received complete",
                        count == len(got) and not disabled,
                        "the FPU is disabled (CPACR)" if disabled
                        else f"{len(got)} lines, the board counted {count}"))
        equal, fp_diff, fpx_diff = compare(got, expected)
        results.append((f"{equal} of {n_fp} arithmetic and conversion results and FPSCR flags equal the "
                        "emulator's", equal == n_fp and not fp_diff, f"{len(fp_diff)} differ" if fp_diff else ""))
        results.append((f"{n_fpx - len(fpx_diff)} of {n_fpx} implementation-defined behaviours equal the "
                        "emulator's", not fpx_diff, f"{len(fpx_diff)} differ" if fpx_diff else ""))
        details = fp_diff[:40] + (["..."] if len(fp_diff) > 40 else []) + fpx_diff

    with tempfile.TemporaryDirectory() as tmp:
        capture = Path(tmp) / "capture.txt"
        capture.write_text("\n".join(lines) + "\n")
        cmd = [sys.executable, str(HERE / "m4_nucleo_f411re.py"), "--from-file", str(capture),
               "--backstep", args.backstep, "--elf", args.elf, "--out-dir", args.out_dir]
        if args.sources_overall:
            cmd.append("--sources-overall")
        r = subprocess.run(cmd, capture_output=True, text=True)
    report = r.stdout.split("----- copy from here -----", 1)[-1].split("----- to here -----", 1)[0]
    m4_items = [l for l in report.splitlines() if l.startswith("- [")]
    m4_failures = report.split("```")[1].strip().splitlines() if report.count("```") >= 2 else []
    for item in m4_items:
        results.append((item[6:], item.startswith("- [x]"), ""))
    if not m4_items:
        results.append(("recordings checked", False, (r.stderr or r.stdout).strip()[-200:]))

    ok = all(passed for _, passed, _ in results)
    print("\n----- copy from here -----")
    print("### M7 hardware test: the FPU on NUCLEO-F411RE, hard-float recordings replayed on the PC")
    for name, passed, d in results:
        print(f"- [{'x' if passed else ' '}] {name}" + (f" ({d})" if d else ""))
    if details or m4_failures:
        print("\n```\n" + "\n".join(details + m4_failures) + "\n```")
    print(f"\n**Result: {'PASS' if ok else 'FAIL'}**")
    print("----- to here -----")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
