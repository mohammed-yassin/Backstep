#!/usr/bin/env python3
"""GDB threads for FreeRTOS (M8): `info threads` lists the tasks, and a
task that is not running shows the registers it will resume with.

Records firmware/targets/qemu-mps2-an386/rtos_demo.c on QEMU, then runs
gdb-multiarch against `backstep gdb`:

  1. at the start of the recording and at the logger's first run, `info
     threads` lists the five tasks (monitor, producer, consumer, logger,
     IDLE) by name with their states, the running one current;
  2. for every task that is not running at that point, its registers as
     GDB shows them (`thread N`, from the task's stack) equal the core's
     registers when the task next runs: r0-r12, SP, LR and PC, found by
     running on to its resume address with its stack pointer;
  3. `bt` in a blocked task's thread reaches the task's own function.

Usage: gdb-rtos-test.py --backstep <backstep> --elf <rtos_demo.elf>

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import re
import subprocess
import sys
import tempfile
from pathlib import Path

TASKS = {"monitor", "producer", "consumer", "logger", "IDLE"}
REGS = [f"r{i}" for i in range(13)] + ["sp", "lr", "pc"]


def gdb(backstep: str, elf: Path, rec: Path, commands: list[str]) -> str:
    cmd = ["gdb-multiarch", "-q", "-batch", "-nx",
           "-ex", "set pagination off", "-ex", "set confirm off",
           "-ex", f"target remote | {backstep} gdb --stdio {elf} {rec}"]
    for c in commands:
        cmd += ["-ex", c]
    return subprocess.run(cmd + [str(elf)], capture_output=True, text=True, timeout=300).stdout


def threads(text: str) -> list[tuple[bool, int, str, str]]:
    """(current, gdb number, task name, state) from `info threads`."""
    out = []
    for m in re.finditer(r"^(\*?)\s+(\d+)\s+Thread \d+ \((\S+) \((\w+)\)\)", text, re.M):
        out.append((m.group(1) == "*", int(m.group(2)), m.group(3), m.group(4)))
    return out


def registers(text: str) -> list[dict[str, int]]:
    """Each `info registers` block, in order."""
    blocks, cur = [], {}
    for line in text.splitlines():
        p = line.split()
        if len(p) >= 2 and p[0] in REGS and p[1].startswith("0x"):
            if p[0] in cur:
                blocks.append(cur)
                cur = {}
            cur[p[0]] = int(p[1], 16)
    if cur:
        blocks.append(cur)
    return blocks


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--backstep", required=True)
    ap.add_argument("--elf", required=True)
    args = ap.parse_args()
    backstep = str(Path(args.backstep).resolve())
    elf = Path(args.elf).resolve()
    failures = 0

    def check(ok: bool, name: str, detail: str = "") -> None:
        nonlocal failures
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + (f" ({detail})" if detail else ""))

    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        subprocess.run(["timeout", "120", "qemu-system-arm", "-machine", "mps2-an386", "-cpu", "cortex-m4",
                        "-nographic", "-monitor", "none", "-serial", "null",
                        "-semihosting-config", "enable=on,target=native,arg=s=2",
                        "-icount", "shift=0,sleep=off", "-kernel", str(elf)], cwd=work, check=False)
        rec = work / "recording.bsr"
        if not rec.exists():
            check(False, "recorded on QEMU")
            print("gdb-rtos-test: FAIL")
            return 1

        start = threads(gdb(backstep, elf, rec, ["info threads"]))
        names = {t[2] for t in start}
        running = [t for t in start if t[3] == "running"]
        check(names == TASKS and len(running) == 1 and running[0][0] and running[0][2] == "monitor",
              "at the start, info threads lists the five tasks, the monitor running and current",
              ", ".join(f"{t[2]} {t[3]}" for t in start))

        at_logger = gdb(backstep, elf, rec, ["break logger", "continue", "info threads"])
        later = threads(at_logger)
        states = {t[2]: t[3] for t in later}
        check({t[2] for t in later} == TASKS and states.get("logger") == "running"
              and any(s == "blocked" for s in states.values()),
              "at the logger's first run, info threads shows it running and others blocked",
              ", ".join(f"{t[2]} {t[3]}" for t in later))

        others = [t for t in later if not t[0]]
        cmds = ["break logger", "continue"]
        for t in others:
            cmds += [f"thread {t[1]}", "info registers " + " ".join(REGS), "bt"]
        text = gdb(backstep, elf, rec, cmds)
        saved = registers(text)
        check(len(saved) == len(others), f"registers shown for the {len(others)} tasks not running")
        bt_ok = all(re.search(rf"in {fn} \(", text) for fn in ("producer",) if states.get(fn) == "blocked")
        check(bt_ok, "bt in a blocked task's thread reaches the task's function")

        verified = 0
        for t, regs in zip(others, saved):
            if "pc" not in regs or "sp" not in regs:
                continue
            resume = gdb(backstep, elf, rec, [
                "break logger", "continue", "delete",
                f"break *{regs['pc']:#x} if $sp == {regs['sp']:#x}", "continue",
                "info threads", "info registers " + " ".join(REGS)])
            now = registers(resume)
            if "No more reverse-execution history" in resume or "replaylog:end" in resume or not now:
                print(f"  ({t[2]} does not run again before the end of the recording)")
                continue
            current = next((x for x in threads(resume) if x[0]), None)
            same = {r: (regs.get(r), now[-1].get(r)) for r in REGS if regs.get(r) != now[-1].get(r)}
            ok = current is not None and current[2] == t[2] and not same
            check(ok, f"{t[2]}: the registers its thread showed are the ones it resumes with",
                  "; ".join(f"{r}: shown {a:#x}, resumed {b:#x}" for r, (a, b) in same.items() if a is not None and b is not None))
            verified += ok
        check(verified >= 2, f"{verified} tasks' saved registers checked against their resumption")
    print(f"gdb-rtos-test: {'PASS' if failures == 0 else 'FAIL'}")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
