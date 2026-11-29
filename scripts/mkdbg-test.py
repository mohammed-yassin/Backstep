#!/usr/bin/env python3
"""M10 test: crash reports for mkdbg from recordings (docs/MKDBG.md).

For each image (soft-float, hard-float, the flight recorder's hard-float
build) and each crash seed, the program faults on QEMU and the recording
ends at the crash. Then:

  1. `backstep mkdbg export` writes the incident bundle mkdbg's probe
     (`wire`) would write for that fault, with the recording attached.
  2. The bundle is read as mkdbg reads it (its key rules and length limits,
     docs/adr/0017-mkdbg-bundles.md): pc, lr, sp and cfsr at most 11 bytes,
     cfsr_decoded at most 255, halt_signal an integer, wire's key order.
  3. Its pc equals the one the firmware's fault handler printed from the
     exception frame on QEMU (independent of the replay), and its signal
     and name are wire's, and a fault bit is set.
  4. `backstep mkdbg check` replays the attachment and agrees with the
     bundle; a dump changed in pc, lr or a register is reported as
     different; `backstep mkdbg show` reads it back.

Usage: mkdbg-test.py --backstep B --elf replay_irq_test.elf [--elf ...] [--crashes N]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import importlib.util
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("replay_irq_test", HERE / "replay-irq-test.py")
irq = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(irq)  # type: ignore[union-attr]

# wire's layout (wire_crash_report_json), "generator" in place of
# "wire_version", then the attachment.
KEYS = ["halt_signal", "halt_signal_name", "registers", "cfsr", "cfsr_decoded", "stack_frames",
        "stack_dump_hex", "timestamp", "generator", "backstep"]
REGISTERS = [f"r{i}" for i in range(13)] + ["sp", "lr", "pc", "xpsr"]
# mkdbg's crash summary (src/replay.c): string fields and their buffers.
LIMITS = {"pc": 11, "lr": 11, "sp": 11, "cfsr": 11, "cfsr_decoded": 255}
HEX = re.compile(r"0x[0-9a-f]{8}")
# wire's signal for the exception taken (HardFault, MemManage, BusFault:
# 11; UsageFault: 4) and the name it gives it.
SIGNALS = {11: "SIGSEGV", 4: "UNKNOWN"}

failures = 0


def check(ok: bool, what: str) -> None:
    global failures
    print(f"  {'PASS' if ok else 'FAIL'}: {what}")
    failures += not ok


def run(cmd: list[str]) -> subprocess.CompletedProcess[str]:
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


def one(backstep: str, elf: Path, seed: int, work: Path, frames: set[str]) -> str | None:
    """Returns why the crash `seed` of `elf` failed, or None; adds the
    kind of exception frame to `frames`."""
    serial = irq.qemu(elf, f"c={seed}", work, fpu="_fp" in elf.name)
    m = re.search(r"crash at 0x([0-9a-fA-F]{8})", serial)
    if m is None or not (work / "recording.bsr").exists():
        return f"no crash recorded: {serial[-200:]!r}"
    crash_pc = int(m.group(1), 16)
    incident = work / "incident"
    incident.mkdir()
    r = run([backstep, "mkdbg", "export", str(elf), str(work / "recording.bsr"), "--out", str(incident)])
    if r.returncode != 0:
        return f"export: {r.returncode} {r.stderr.strip()}"
    frame = re.search(r"^frame: (\d+) words on the (\w+)", r.stdout, re.MULTILINE)
    if frame is None:
        return f"export printed no frame: {r.stdout!r}"
    frames.add(f"{frame.group(1)}-word frames on the {frame.group(2)}")
    path = incident / "bundle.json"
    text = path.read_text()
    bundle = json.loads(text)
    if list(bundle) != KEYS:
        return f"keys {list(bundle)}"
    regs = bundle["registers"]
    if list(regs) != REGISTERS or not all(HEX.fullmatch(v) for v in regs.values()):
        return f"registers {regs}"
    summary = {"pc": regs["pc"], "lr": regs["lr"], "sp": regs["sp"], "cfsr": bundle["cfsr"],
               "cfsr_decoded": bundle["cfsr_decoded"]}
    for key, limit in LIMITS.items():
        if not isinstance(summary[key], str) or len(summary[key].encode()) > limit:
            return f"{key} {summary[key]!r} beyond mkdbg's {limit} bytes"
    if not isinstance(bundle["halt_signal"], int):
        return "halt_signal not an integer"
    if int(regs["pc"], 16) != crash_pc:
        return f"pc {regs['pc']}, the fault handler saw 0x{crash_pc:08x}"
    cfsr = int(bundle["cfsr"], 16)
    if cfsr == 0 or SIGNALS.get(bundle["halt_signal"]) != bundle["halt_signal_name"] \
            or not bundle["cfsr_decoded"]:
        return f"signal {bundle['halt_signal']} for CFSR {bundle['cfsr']} ({bundle['cfsr_decoded']!r})"
    if len(bundle["stack_dump_hex"]) % 8 or len(bundle["stack_dump_hex"]) > 512:
        return f"stack dump of {len(bundle['stack_dump_hex'])} hex digits"
    if bundle["backstep"]["recording"] != "backstep/recording.bsr":
        return f"attachment {bundle['backstep']}"
    r = run([backstep, "mkdbg", "check", str(incident), str(elf)])
    if r.returncode != 0 or "DIFFER" in r.stdout:
        return f"check: {r.returncode} {r.stdout.strip()} {r.stderr.strip()}"
    r = run([backstep, "mkdbg", "show", str(incident)])
    if r.returncode != 0:
        return f"show: {r.returncode} {r.stderr.strip()}"
    for name in ("pc", "lr", "r4"):
        value = regs[name]
        changed = text.replace(f'"{name}": "{value}"', f'"{name}": "0x{int(value, 16) ^ 4:08x}"', 1)
        path.write_text(changed)
        r = run([backstep, "mkdbg", "check", str(incident), str(elf)])
        if r.returncode != 1 or "DIFFER" not in r.stdout:
            return f"a changed {name} was not reported: {r.returncode} {r.stdout.strip()}"
    path.write_text(text)
    return None


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--backstep", required=True)
    ap.add_argument("--elf", type=Path, action="append", required=True)
    ap.add_argument("--crashes", type=int, default=3)
    args = ap.parse_args()
    backstep = str(Path(args.backstep).resolve())
    for elf in (e.resolve() for e in args.elf):
        print(f"== {elf.name}")
        bad: list[str] = []
        frames: set[str] = set()
        for seed in range(1, args.crashes + 1):
            with tempfile.TemporaryDirectory(prefix="bs-mkdbg-") as tmp:
                why = one(backstep, elf, seed, Path(tmp), frames)
            if why is not None:
                bad.append(f"seed {seed}: {why}")
        for line in bad:
            print(f"    {line}")
        check(not bad, f"{args.crashes - len(bad)} of {args.crashes} crashes exported as mkdbg crash reports "
              f"(wire's layout, mkdbg's limits, the fault handler's pc; {', '.join(sorted(frames))}), "
              "checked against the replay, changed dumps reported")
        if "_fp" in elf.name:
            check("26-word frames on the MSP" in frames, "a hard-float crash is read from a frame with the FP part")
    print(f"mkdbg-test: {'PASS' if failures == 0 else 'FAIL'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
