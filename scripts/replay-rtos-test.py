#!/usr/bin/env python3
"""FreeRTOS replay test (M8): firmware/targets/qemu-mps2-an386/rtos_demo.c
(four tasks, three queues, a timer interrupt and the kernel's tick),
recorded from inside a task on QEMU, replays exactly.

Checks:
  1. every run (default 20, seeds 1..N, each a different interrupt
     period) replays exactly with `backstep replay`: every peripheral
     load, every interrupt at its recorded position, the end registers
     and RAM checksum;
  2. interrupts arrived in tasks: from code on the process stack, on at
     least three tasks' stacks;
  3. for 3 runs, QEMU's own instruction trace of the recorded stretch
     equals the replayed trace state for state (registers, xPSR, S0-S31
     and FPSCR), outside the capture code;
  4. corrupting one interrupt's position or one peripheral load
     (re-signed) makes replay fail.

Usage: replay-rtos-test.py --backstep <backstep> --elf <rtos_demo.elf> [--runs N] [--traces N]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import importlib.util
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent


def _load(name: str, file: str):
    spec = importlib.util.spec_from_file_location(name, HERE / file)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)  # type: ignore[union-attr]
    return module


irq = _load("replay_irq_test", "replay-irq-test.py")
m3 = irq.m3
irq.STUBS = ("SysTick_Handler", "timer_stub")


# Run outside the recorded stretch, by far most of the instructions
# (checksums, the snapshot copy, startup zeroing, writing the file): left
# out of QEMU's trace (-dfilter), which is otherwise gigabytes.
NOT_TRACED = ("bs_crc32_update", "Reset_Handler", "record_save", "record_finish", "bs_record_write",
              "bs_snapshot_header_build", "emit", "chunk", "put", "test_putc", "test_puts")
LOG_LIMIT_KB = 4_000_000  # and never more than 4 GB of log


def qemu(elf: Path, arg: str, work: Path, trace: Path | None = None) -> str:
    """Run the demo on QEMU (-icount sleep=off: the idle task's WFI skips
    to the next interrupt, so runs are deterministic and short)."""
    cmd = ["timeout", "300", "qemu-system-arm", "-machine", "mps2-an386", "-cpu", "cortex-m4",
           "-nographic", "-monitor", "none", "-serial", "stdio",
           "-semihosting-config", f"enable=on,target=native,arg={arg}", "-icount", "shift=0,sleep=off"]
    if trace is not None:
        ranges = sorted(r for name, r in function_ranges(elf).items() if name in NOT_TRACED)
        keep, start = [], 0
        for a, b in ranges:
            if a > start:
                keep.append(f"{start:#x}..{a - 1:#x}")
            start = max(start, b)
        keep.append(f"{start:#x}..0xffffffff")
        cmd += ["-accel", "tcg,one-insn-per-tb=on", "-d", "cpu,fpu,exec,nochain", "-D", str(trace),
                "-dfilter", ",".join(keep)]
    r = subprocess.run(["bash", "-c", f'ulimit -f {LOG_LIMIT_KB}; exec "$@"', "qemu"] + cmd +
                       ["-kernel", str(elf)], cwd=work, capture_output=True, text=True)
    return r.stdout.replace("\r", "")


def function_ranges(elf: Path) -> dict[str, tuple[int, int]]:
    out = subprocess.run(["arm-none-eabi-nm", "-S", "--defined-only", str(elf)],
                         capture_output=True, text=True, check=True).stdout
    ranges = {}
    for line in out.splitlines():
        p = line.split()
        if len(p) == 4 and p[2] in "tT":
            a = int(p[0], 16) & ~1
            ranges[p[3]] = (a, a + int(p[1], 16))
    return ranges


def wfi_addresses(elf: Path) -> set[int]:
    out = subprocess.run(["arm-none-eabi-objdump", "-d", str(elf)], capture_output=True, text=True,
                         check=True).stdout
    return {int(l.split(":")[0], 16) for l in out.splitlines() if "\twfi" in l and ":" in l}


def compare_traces(qemu_log: Path, replay_trace: Path, stop_pc: int, capture, stubs,
                   wfi: set[int]) -> tuple[str | None, int]:
    """As replay-irq-test.py's, plus one more QEMU artefact: after a WFI
    that an interrupt ends, QEMU logs the state at the next instruction
    before it takes the interrupt there; the instruction does not run (the
    interrupt returns to it), so that state is dropped."""
    replayed = irq.filtered(irq.difftest.parse(replay_trace.read_text(), True), capture, stubs)
    states = irq.qemu_states(qemu_log, True, replayed[0][15], stop_pc)
    if states is None:
        return f"QEMU never reached the start pc {replayed[0][15]:#x}", 0
    after_wfi = {a + 2 for a in wfi}
    states = [st for i, st in enumerate(states)
              if not (st[15] in after_wfi and i + 1 < len(states) and states[i + 1][16] & 0x1FF != 0
                      and i > 0 and states[i - 1][15] in wfi)]
    recorded = irq.filtered(states, capture, stubs)
    if recorded == replayed:
        return None, len(replayed)
    for i, (a, b) in enumerate(zip(recorded, replayed)):
        if a != b:
            diffs = [f"{n}: qemu {x:08x} replay {y:08x}"
                     for n, x, y in zip(irq.difftest.names(), a, b) if x != y]
            return f"state {i} (pc {a[15]:#x}) differs: " + "; ".join(diffs), i
    return f"{len(recorded)} QEMU states vs {len(replayed)} replayed", 0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--backstep", required=True)
    ap.add_argument("--elf", required=True)
    ap.add_argument("--runs", type=int, default=20)
    ap.add_argument("--traces", type=int, default=3)
    args = ap.parse_args()
    backstep = str(Path(args.backstep).resolve())
    elf = Path(args.elf).resolve()
    failures = 0

    def check(ok: bool, name: str, detail: str = "") -> None:
        nonlocal failures
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + (f" ({detail})" if detail else ""))

    def replay(rec: Path, trace: Path | None = None) -> tuple[int, str]:
        cmd = [backstep, "replay", str(elf), str(rec)] + (["--trace", str(trace)] if trace else [])
        r = subprocess.run(cmd, capture_output=True, text=True)
        return r.returncode, (r.stdout.splitlines()[0] if r.returncode == 0 else r.stderr.strip())

    functions = function_ranges(elf)
    capture, stubs = irq.symbols_with_sizes(elf)
    with tempfile.TemporaryDirectory() as tmp:
        passed = total = from_tasks = 0
        interrupted: set[str] = set()
        stacks: set[int] = set()
        sample = b""
        for s in range(1, args.runs + 1):
            work = Path(tmp) / f"s{s}"
            work.mkdir()
            serial = qemu(elf, f"s={s}", work)
            rec = work / "recording.bsr"
            if "RESULT PASS" not in serial or not rec.exists():
                check(False, f"seed {s}: recorded on QEMU", serial.strip()[-300:])
                continue
            code, summary = replay(rec)
            if code != 0:
                check(False, f"seed {s}: replay", summary)
                continue
            passed += 1
            data = rec.read_bytes()
            evs = irq.events(data)
            total += len(evs)
            for e in evs:
                # Thread mode on the process stack: a task was interrupted.
                if e[17] & 0x1FF == 0:
                    from_tasks += 1
                    stacks.add(e[14] >> 10)  # the task's stack, to 1 KB
                    interrupted.update(n for n, (a, b) in functions.items() if a <= e[16] < b)
            if s == 2:
                sample = data
        check(passed == args.runs, f"{passed} of {args.runs} FreeRTOS recordings replay exactly",
              f"{total} interrupts, {from_tasks} of them in tasks")
        check(len(stacks) >= 3 and len(interrupted) >= 3,
              "interrupts arrived in several tasks (on their own stacks) and functions",
              f"{len(stacks)} stacks; " + ", ".join(sorted(interrupted)[:12]))

        for s in range(1, args.traces + 1):
            work = Path(tmp) / f"t{s}"
            work.mkdir()
            log = work / "qemu.log"
            qemu(elf, f"s={s}", work, trace=log)
            rec = work / "recording.bsr"
            trace = work / "replay.trace"
            code, summary = replay(rec, trace)
            if code != 0:
                check(False, f"trace run s={s}: replay", summary)
                continue
            stop_pc = int(subprocess.run(["arm-none-eabi-nm", str(elf)], capture_output=True, text=True,
                                         check=True).stdout.split(" T bs_snapshot_take")[0].split()[-1], 16)
            diff, n = compare_traces(log, trace, stop_pc, capture, stubs, wfi_addresses(elf))
            check(diff is None, f"trace run s={s}: {n} replayed states identical to QEMU's", diff or "")
            log.unlink()

        if sample:
            cases = misses = 0
            path = Path(tmp) / "corrupt.bsr"
            for name, bad, expected in irq.irq_corruptions(sample):
                if "exception number" in name:
                    continue  # the demo has no interrupt 24/25 handler to confuse
                if "stack top" in name:
                    # The stack hash reads at most 128 bytes above the
                    # interrupted SP; the main stack's top, 64 bytes lower,
                    # is still far above a task's stack.
                    continue
                path.write_bytes(bad)
                code, detail = replay(path)
                cases += 1
                if code != expected:
                    misses += 1
                    print(f"FAIL corrupted {name}: exit {code}, expected {expected}: {detail}")
            parts = [(k, bytearray(p)) for k, p in m3.chunks(sample)]
            mmio = dict((k.decode().strip(), p) for k, p in parts)["MMIO"]
            struct.pack_into("<I", mmio, 8 + 16 * 10 + 4, struct.unpack_from("<I", mmio, 8 + 16 * 10 + 4)[0] ^ 1)
            path.write_bytes(m3.sign(parts))
            code, _ = replay(path)
            cases += 1
            misses += code != 1
            check(misses == 0, f"{cases - misses} of {cases} re-signed corruptions detected by replay")
    print(f"replay-rtos-test: {'PASS' if failures == 0 else 'FAIL'}")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
