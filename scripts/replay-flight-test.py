#!/usr/bin/env python3
"""M9 test: the flight recorder on QEMU (docs/adr/0016-flight-recorder.md).

replay_irq_test_flight.elf runs the M4 workload (nested interrupts from
three sources at random rates, peripheral polling) under the flight
recorder: a checkpoint every 4 rounds, rings small enough to wrap many
times, the recording written at the end is the last stretch that fit.

  1. Runs: --runs seeds of the image and of its hard-float build
     (--fp-elf); each recording must replay exactly, and its history must
     have wrapped (segments evicted).
  2. Crashes: the main code faults; the stop in the fault handler ends the
     recording, which replays to the crash.
  3. Resets: after the stop the core resets (SYSRESETREQ); the recording,
     in memory that survived, is written after the restart and replays.
     Damaged events or a damaged store after the reset must be refused, and
     so must a recording whose newest segment overflowed its ring.
  4. Watchdogs: the core resets in the middle of the run, from a timer
     handler, with no stop. After the restart the recorder finds where the
     events end from their laps, and the recording (version 5, an open end)
     replays every event up to the reset the program requested. That holds
     before the rings first wrap too. GDB runs to that end and back.
  5. Traces: QEMU's instruction trace from the recording's first snapshot
     (a checkpoint late in the run) to its end equals the replay, state for
     state, checkpoints and interrupts included (recorder code left out).
  6. FreeRTOS (--rtos-elf): the M8 demo's monitor task runs the flight
     recorder and takes the checkpoints from its own stack; each recording
     (the heap and every task in it) replays exactly.
  7. RAM: the recorder's sections, from the linker map, within --budget.
  8. Overhead: the cost of a trapped load with the ring (mmio_trap_test's
     MEASURE line) within 5% of M1's, and a checkpoint's cost per byte of
     RAM within the target.

Usage: replay-flight-test.py --backstep B --elf replay_irq_test_flight.elf
       [--fp-elf ..._fp.elf] [--trap-elf mmio_trap_test.elf] [--rtos-elf rtos_demo_flight.elf] [--runs N]
       [--crashes N] [--resets N] [--watchdogs N] [--traces N] [--budget BYTES]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import importlib.util
import re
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
difftest = irq.difftest

# The cost of a trapped load, M1 (ADR 0003, as measured on QEMU after M7's
# multi-word loads): the ring may add at most 5%.
M1_TRAP_INSTRUCTIONS = 255
TRAP_TARGET = M1_TRAP_INSTRUCTIONS * 105 // 100
# A checkpoint's cost per byte of RAM snapshotted (ADR 0016).
CHECKPOINT_TARGET_PER_BYTE = 10
TIMER_TICK_INSTRUCTIONS = 40  # the 25 MHz dual timer under -icount shift=0

# Recorder code: run on the chip, not in replay (bs_flight_checkpoint, the
# wrapper, runs in both and is compared like an interrupt stub).
CAPTURE_FILES = irq.CAPTURE_FILES + ("flight.c", "bs_pack.c", "snapshot.c")
WRAPPER = "bs_flight_checkpoint"
# Left out of QEMU's trace: they never run inside the replayed
# instructions (recorder code, start-up) and are by far most of the
# instructions. Not the console's: a watchdog run prints in the stretch.
NOT_TRACED = ("flight_save", "flight_finish", "bs_flight_write", "bs_pack_word", "bs_crc32_update",
              "bs_snapshot_header_build", "Reset_Handler", "emit", "chunk_data", "events_crc",
              "check_snapshot", "bs_flight_saved", "crc_ram", "recover")
LOG_LIMIT_KB = 4_000_000


def ranges(elf: Path) -> tuple[list[tuple[int, int]], list[tuple[int, int]], dict[str, tuple[int, int]]]:
    """(recorder code, stubs and the checkpoint wrapper, every function)."""
    out = subprocess.run(["arm-none-eabi-nm", "-l", "-S", "--defined-only", str(elf)],
                         capture_output=True, text=True, check=True).stdout
    capture, stubs, functions = [], [], {}
    for line in out.splitlines():
        p = line.split()
        if len(p) < 4 or p[2].lower() != "t":
            continue
        start, size = int(p[0], 16) & ~1, int(p[1], 16)
        functions[p[3]] = (start, start + size)
        if p[3] in irq.STUBS or p[3] == WRAPPER:
            stubs.append((start, start + size))
        elif p[3] in irq.CAPTURE_VECTORS or (len(p) > 4 and any(f"/{f}:" in p[4] for f in CAPTURE_FILES)):
            capture.append((start, start + size))
    return capture, stubs, functions


def qemu(elf: Path, arg: str, work: Path, trace: Path | None = None,
         functions: dict[str, tuple[int, int]] | None = None, fpu: bool = False,
         rtos: bool = False) -> str:
    """Run an image on QEMU (an RTOS one with -icount sleep=off: the idle
    task's WFI skips to the next interrupt)."""
    cmd = ["timeout", "300", "qemu-system-arm", "-machine", "mps2-an386", "-cpu", "cortex-m4",
           "-nographic", "-monitor", "none", "-serial", "stdio",
           "-semihosting-config", f"enable=on,target=native,arg={arg}",
           "-icount", "shift=0,sleep=off" if rtos else "shift=0"]
    if trace is not None and functions is not None:
        skip = sorted(r for name, r in functions.items() if name in NOT_TRACED)
        keep, start = [], 0
        for a, b in skip:
            if a > start:
                keep.append(f"{start:#x}..{a - 1:#x}")
            start = max(start, b)
        keep.append(f"{start:#x}..0xffffffff")
        cmd += ["-accel", "tcg,one-insn-per-tb=on", "-d", "cpu,fpu,exec,nochain" if fpu else "cpu,exec,nochain",
                "-D", str(trace), "-dfilter", ",".join(keep)]
    r = subprocess.run(["bash", "-c", f'ulimit -f {LOG_LIMIT_KB}; exec "$@"', "qemu"] + cmd +
                       ["-kernel", str(elf.resolve())], cwd=work, capture_output=True, text=True)
    return r.stdout.replace("\r", "")


def status(serial: str) -> dict[str, int]:
    """The first "flight:" line's counters."""
    m = re.search(r"^flight: (.*)$", serial, re.M)
    if not m:
        return {}
    words = m.group(1).split()
    return {words[i]: int(words[i + 1]) for i in range(0, len(words) - 1, 2)}


LIBC = ("memcpy", "memset")  # called by recorder code too (struct copies)


def compare_traces(qemu_log: Path, replay_trace: Path, capture, stubs, libc,
                   fpu: bool) -> tuple[str | None, int]:
    """None if QEMU's states, from the one equal to the replay's first,
    equal the replay's, else the first difference; states compared. The
    log is read in pieces (it is large). A C library helper called by
    recorder code (LR in it) counts as recorder code."""
    replayed = irq.filtered(difftest.parse(replay_trace.read_text(), fpu), capture, stubs)
    at = None  # index into replayed of the next state to compare
    last: tuple[int, ...] | None = None

    def take(states) -> str | None:
        nonlocal at, last
        for s in states:
            if irq.inside(s[15], capture) or (irq.inside(s[15], libc) and irq.inside(s[14], capture)):
                continue
            if irq.inside(s[15], stubs):
                s = tuple(0 if i in irq.SCRATCH else (v & ~irq.FLAGS if i == 16 else v)
                          for i, v in enumerate(s))
            if s == last:
                continue
            last = s
            if at is None:
                if s == replayed[0]:
                    at = 1
                continue
            if at == len(replayed):
                return "done"
            if s != replayed[at]:
                diffs = [f"{n}: qemu {x:08x} replay {y:08x}"
                         for n, x, y in zip(difftest.names(), s, replayed[at]) if x != y]
                return f"state {at} (pc {s[15]:#x}) differs: " + "; ".join(diffs)
            at += 1
        return None

    with qemu_log.open() as f:
        piece: list[str] = []
        for line in f:
            if len(piece) >= 200_000 and line.startswith("Trace"):
                r = take(difftest.parse("".join(piece), fpu))
                if r == "done":
                    return None, len(replayed)
                if r:
                    return r, at or 0
                piece = []
            piece.append(line)
        r = take(difftest.parse("".join(piece), fpu))
    if r == "done" or at == len(replayed):
        return None, len(replayed)
    if r:
        return r, at or 0
    if at is None:
        return "QEMU never reached the recording's first state", 0
    return f"QEMU's trace ended after {at} of {len(replayed)} states", at


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--backstep", required=True)
    ap.add_argument("--elf", required=True, type=Path)
    ap.add_argument("--fp-elf", type=Path)
    ap.add_argument("--trap-elf", type=Path)
    ap.add_argument("--rtos-elf", type=Path)
    ap.add_argument("--rtos-runs", type=int, default=5)
    ap.add_argument("--runs", type=int, default=20)
    ap.add_argument("--crashes", type=int, default=5)
    ap.add_argument("--resets", type=int, default=5)
    ap.add_argument("--watchdogs", type=int, default=5)
    ap.add_argument("--traces", type=int, default=2)
    ap.add_argument("--budget", type=int, default=45056)
    args = ap.parse_args()
    failures = 0

    def check(ok: bool, name: str, detail: str = "") -> None:
        nonlocal failures
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} {name}" + (f"\n    {detail}" if detail and not ok else ""))

    def replay(elf: Path, rec: Path, trace: Path | None = None, open_end: bool = False) -> tuple[bool, str]:
        cmd = [str(Path(args.backstep).resolve()), "replay", str(elf), str(rec)] + (["--trace", str(trace)] if trace else [])
        r = subprocess.run(cmd, capture_output=True, text=True)
        # An open end must be the reset the program requested: every event
        # the recorder found, up to it (one missing would end it earlier).
        end_ok = ("up to the system reset the program requests" in r.stdout) == open_end
        return (r.returncode == 0 and "replay: PASS" in r.stdout and end_ok,
                (r.stdout + r.stderr).strip()[-400:])

    images = [(args.elf, False)] + ([(args.fp_elf, True)] if args.fp_elf else [])
    with tempfile.TemporaryDirectory() as tmp:
        for elf, fpu in images if args.runs else []:
            kind = "hard-float " if fpu else ""
            ok = evicted = loads = interrupts = 0
            for seed in range(1, args.runs + 1):
                work = Path(tmp) / f"r{seed}{int(fpu)}"
                work.mkdir()
                serial = qemu(elf, f"s={seed}", work)
                st = status(serial)
                good, detail = replay(elf, work / "recording.bsr") if "RESULT PASS" in serial else (False, serial[-300:])
                if good and st.get("evicted", 0) > 0 and st.get("segments", 0) >= 1:
                    ok += 1
                    evicted += st["evicted"]
                    loads += st["loads"]
                    interrupts += st["interrupts"]
                elif not good:
                    print(f"    {kind}seed {seed}: {detail}")
                else:
                    print(f"    {kind}seed {seed}: the history never wrapped: {st}")
            check(ok == args.runs, f"{ok} of {args.runs} {kind}flight recordings replay exactly, each the "
                  f"last stretch of a longer run ({evicted} segments evicted; {loads} loads and "
                  f"{interrupts} interrupts replayed)")

        elf = args.elf
        ok = 0
        for seed in range(1, args.crashes + 1):
            work = Path(tmp) / f"c{seed}"
            work.mkdir()
            serial = qemu(elf, f"c={seed}", work)
            good, detail = replay(elf, work / "recording.bsr") if "crash at" in serial else (False, serial[-300:])
            ok += good and "RESULT PASS" in serial
            if not good:
                print(f"    crash seed {seed}: {detail}")
        if args.crashes:
            check(ok == args.crashes, f"{ok} of {args.crashes} crash recordings (stopped in the fault handler) "
                  "replay to the crash")

        ok = 0
        for seed in range(1, args.resets + 1):
            work = Path(tmp) / f"x{seed}"
            work.mkdir()
            serial = qemu(elf, f"r={seed}", work)
            survived = "resetting" in serial and "recovered" in serial
            good, detail = replay(elf, work / "recording.bsr") if survived else (False, serial[-300:])
            ok += good and "RESULT PASS" in serial
            if not good:
                print(f"    reset seed {seed}: {detail}")
        if args.resets:
            check(ok == args.resets, f"{ok} of {args.resets} recordings survive a reset (SYSRESETREQ), are "
                  "written after the restart and replay exactly")

        ok = 0
        cases = [f"w={seed}" for seed in range(1, args.watchdogs + 1)] + (["w=7:n=8"] if args.watchdogs else [])
        for arg in cases:
            work = Path(tmp) / f"w{arg[2:].replace(':', '')}"
            work.mkdir()
            serial = qemu(elf, arg, work)
            rec = work / "recording.bsr"
            good, detail = replay(elf, rec, open_end=True) if "recovered" in serial else (False, serial[-300:])
            ok += good and "RESULT PASS" in serial and rec.read_bytes()[4] == 5
            if not good:
                print(f"    watchdog {arg}: {detail}")
            if good and arg == cases[0]:
                gdb = subprocess.run(
                    ["gdb-multiarch", "-q", "-batch", "-nx", "-ex", "set pagination off", "-ex", f"file {elf}",
                     "-ex", f"target remote | {Path(args.backstep).resolve()} gdb --stdio {elf} {rec}",
                     "-ex", "continue", "-ex", "reverse-stepi", "-ex", "bt 2"],
                    capture_output=True, text=True, timeout=300)
                check("in reset_core ()" in gdb.stdout and "timer1_isr ()" in gdb.stdout,
                      "GDB on a watchdog recording: continue reaches the reset in the timer handler, "
                      "and runs back from it", (gdb.stdout + gdb.stderr)[-400:])
        if cases:
            check(ok == len(cases), f"{ok} of {len(cases)} recordings a reset cut short (no stop: a "
                  "watchdog, one before the rings first wrap) are recovered after the restart and replay "
                  "every event, to the reset (version 5, open end)")

        for mode, what in (("x", "damaged events"), ("z", "a damaged store")):
            work = Path(tmp) / f"d{mode}"
            work.mkdir()
            serial = qemu(elf, f"{mode}=1", work)
            rec = work / "recording.bsr"
            check("recovered" in serial and "PASS no recording written (refused)" in serial
                  and (not rec.exists() or rec.stat().st_size == 0),
                  f"a recording with {what} after the reset is refused", serial[-300:])
        work = Path(tmp) / "overflow"
        work.mkdir()
        serial = qemu(elf, "a=6", work)
        check(status(serial).get("overflows", 0) > 0 and "PASS no recording written (refused)" in serial,
              "a segment whose events overflow a ring gives no recording (counted as an overflow)",
              serial[-300:])

        for n in range(args.traces):
            elf_t, fpu = images[n % len(images)]
            arg = (("c=2", "w=3")[n % 2] if n >= 2 else f"s={n + 1}")
            work = Path(tmp) / f"t{n}"
            work.mkdir()
            capture, stubs, functions = ranges(elf_t)
            log = work / "qemu.log"
            serial = qemu(elf_t, arg, work, log, functions, fpu)
            st = status(serial)
            trace = work / "replay.trace"
            good, detail = replay(elf_t, work / "recording.bsr", trace, open_end=arg.startswith("w"))
            if not good:
                check(False, f"trace run {arg}: replay", detail)
                continue
            libc = [functions[f] for f in LIBC if f in functions]
            diff, compared = compare_traces(log, trace, capture, stubs, libc, fpu)
            check(diff is None, f"trace run {arg}{' (hard float)' if fpu else ''}: {compared} replayed "
                  f"states identical to QEMU's, from a checkpoint after {st.get('evicted', 0)} evicted "
                  f"segments ({st.get('interrupts', 0)} interrupts)", diff or "")
            log.unlink()
            trace.unlink()

        if args.rtos_elf:
            ok = evicted = 0
            for seed in range(1, args.rtos_runs + 1):
                work = Path(tmp) / f"rtos{seed}"
                work.mkdir()
                serial = qemu(args.rtos_elf, f"s={seed}", work, rtos=True)
                st = status(serial)
                good, detail = (replay(args.rtos_elf, work / "recording.bsr") if "RESULT PASS" in serial
                                else (False, serial[-300:]))
                if good and st.get("evicted", 0) > 0:
                    ok += 1
                    evicted += st["evicted"]
                else:
                    print(f"    FreeRTOS seed {seed}: {detail if not good else st}")
            check(ok == args.rtos_runs, f"{ok} of {args.rtos_runs} FreeRTOS flight recordings, checkpoints "
                  f"taken from a task, replay exactly ({evicted} segments evicted)")

    r = subprocess.run([sys.executable, str(HERE / "ram-budget.py"), str(args.elf.with_suffix(".map")),
                        "--budget", str(args.budget)], capture_output=True, text=True)
    print(r.stdout.rstrip())
    check(r.returncode == 0, f"the recorder's RAM, from the linker map, is within {args.budget} bytes")

    serial = qemu(args.elf, "s=1", Path(tempfile.gettempdir()))
    m = re.search(r"MEASURE checkpoint_timer_ticks max=(\d+) mean=(\d+)", serial)
    raw = status(serial).get("snapshot", 0)
    if m and raw:
        per_byte = int(m.group(1)) * TIMER_TICK_INSTRUCTIONS / raw
        check(per_byte <= CHECKPOINT_TARGET_PER_BYTE,
              f"a checkpoint costs {per_byte:.1f} instructions per byte of RAM snapshotted at most "
              f"({int(m.group(1)) * TIMER_TICK_INSTRUCTIONS} for {raw} bytes, packed into "
              f"{status(serial).get('packed', 0)}), target {CHECKPOINT_TARGET_PER_BYTE}")
    else:
        check(False, "checkpoint cost measured", serial[-300:])
    if args.trap_elf:
        r = subprocess.run(["timeout", "60", "qemu-system-arm", "-machine", "mps2-an386", "-cpu", "cortex-m4",
                            "-nographic", "-monitor", "none", "-serial", "stdio", "-semihosting-config",
                            "enable=on,target=native", "-icount", "shift=0", "-kernel", str(args.trap_elf)],
                           capture_output=True, text=True)
        m = re.search(r"extra_instructions_per_trapped_load=(\d+) ring=(\d+)", r.stdout)
        if m:
            plain, ring = int(m.group(1)), int(m.group(2))
            check(ring <= TRAP_TARGET and plain <= TRAP_TARGET,
                  f"a trapped load costs {ring} instructions with the ring ({plain} without), "
                  f"M1's {M1_TRAP_INSTRUCTIONS} + 5% at most ({TRAP_TARGET})")
        else:
            check(False, "trapped-load cost measured", r.stdout[-300:])

    print(f"replay-flight-test: {'PASS' if failures == 0 else 'FAIL'}")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
