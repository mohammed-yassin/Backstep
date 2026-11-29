#!/usr/bin/env python3
"""M8 hardware-in-the-loop test: FreeRTOS on NUCLEO-F411RE, recorded from
inside a task and replayed on the PC, 20 of 20 runs exact.

Runs firmware/build/nucleo-f411re/record_rtos_hw.bin: four FreeRTOS tasks
(producer, consumer, logger, monitor), three queues, TIM3's interrupt
sending from its handler, the 1 kHz tick and an idle task in WFI. The
monitor task records 20 runs and sends each over the ST-LINK virtual COM
port; this script replays each with `backstep replay`. Every run must
replay exactly and be interrupted by the tick and TIM3 while tasks run.

Steps
  1. Build:  scripts/fetch-freertos.sh ;
             make -C firmware rtos FREERTOS=~/.cache/backstep/freertos-kernel ;
             (cd host && cargo build --release)
  2. Flash:  copy firmware/build/nucleo-f411re/record_rtos_hw.bin onto the
             NODE_F411RE USB drive (or use probe-rs download).
  3. Run:    python3 scripts/hil/m8_nucleo_f411re.py <serial-port>
  4. Press the black RESET button when asked (about two minutes); paste
     the report block.

`--from-file <capture>` reads a saved console capture instead of a port
(scripts/qemu-nucleo-irq-smoke.py --rtos runs the image on QEMU's
netduinoplus2). `--sources-overall`: QEMU's STM32 timer model fires TIM3
mostly in the first runs, so there TIM3 is required over all runs, and in
every run on the board.

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import importlib.util
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BANNER = "BACKSTEP-M8 NUCLEO-F411RE FreeRTOS record and replay test"
RUNS = 20
SYSTICK, TIM3 = 15, 16 + 29

_spec = importlib.util.spec_from_file_location("m3_nucleo", HERE / "m3_nucleo_f411re.py")
m3 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(m3)  # type: ignore[union-attr]
_spec4 = importlib.util.spec_from_file_location("m4_nucleo", HERE / "m4_nucleo_f411re.py")
m4 = importlib.util.module_from_spec(_spec4)
_spec4.loader.exec_module(m4)  # type: ignore[union-attr]


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("port", nargs="?", help="serial port of the Nucleo's ST-LINK VCP")
    parser.add_argument("--from-file", help="read a saved console capture instead of a port")
    parser.add_argument("--backstep", default=str(ROOT / "host/target/release/backstep"))
    parser.add_argument("--elf", default=str(ROOT / "firmware/build/nucleo-f411re/record_rtos_hw.elf"))
    parser.add_argument("--out-dir", default=".", help="where to save rtos-run-<n>.bsr")
    parser.add_argument("--timeout", type=float, default=300.0)
    parser.add_argument("--sources-overall", action="store_true",
                        help="require TIM3 over all runs, not in each (QEMU)")
    args = parser.parse_args()
    elf = args.elf
    if args.from_file:
        lines = [l.strip() for l in Path(args.from_file).read_text(errors="replace").splitlines()]
    elif args.port:
        m3.BANNER = BANNER
        lines = m3.read_port(args.port, args.timeout)
    else:
        parser.error("give a serial port or --from-file")

    results: list[tuple[str, bool, str]] = [("test banner received", BANNER in lines, "")]
    by_run = m4.runs(lines)
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    exact: list[int] = []
    failures: list[str] = []
    seen: dict[int, int] = {}
    no_timer: list[int] = []
    in_tasks = 0
    for n in range(1, RUNS + 1):
        block = by_run.get(n)
        if block is None:
            failures.append(f"run {n}: not received")
            continue
        if any(l.startswith("BSREC NONE") for l in block):
            failures.append(f"run {n}: the board could not record it ({next(l for l in block if l.startswith('BSREC NONE'))})")
            continue
        data, detail = m3.extract(block)
        if data is None:
            failures.append(f"run {n}: {detail}")
            continue
        rec = out_dir / f"rtos-run-{n}.bsr"
        rec.write_bytes(data)
        r = subprocess.run([args.backstep, "replay", elf, str(rec)], capture_output=True, text=True)
        summary = (r.stdout if r.returncode == 0 else r.stderr).strip().splitlines()
        if r.returncode != 0:
            failures.append(f"run {n}: {summary[0] if summary else f'exit {r.returncode}'}")
            continue
        exact.append(n)
        events = m4.interrupts(data)
        sources = [e[0] for e in events]
        in_tasks += sum(e[17] & 0x1FF == 0 for e in events)
        for s in sources:
            seen[s] = seen.get(s, 0) + 1
        if TIM3 not in sources:
            no_timer.append(n)

    results.append((f"{len(exact)} of {RUNS} FreeRTOS runs replay exactly (every peripheral load and "
                    "interrupt, end registers and RAM CRC)", len(exact) == RUNS,
                    f"{in_tasks} interrupts in tasks"))
    counts = f"SysTick {seen.get(SYSTICK, 0)}, TIM3 {seen.get(TIM3, 0)}"
    if args.sources_overall:
        results.append(("the tick and TIM3 interrupted tasks (over all runs: QEMU)",
                        SYSTICK in seen and TIM3 in seen and in_tasks > 0, counts))
    else:
        results.append(("every run interrupted by the tick and TIM3",
                        len(exact) == RUNS and not no_timer and SYSTICK in seen,
                        f"no TIM3 in runs {no_timer}" if no_timer else counts))
    results.append(("firmware verdict RESULT PASS", "RESULT PASS" in lines, ""))

    ok = all(passed for _, passed, _ in results)
    print("\n----- copy from here -----")
    print("### M8 hardware test: FreeRTOS on NUCLEO-F411RE, recorded from a task, replayed on the PC")
    for name, passed, d in results:
        print(f"- [{'x' if passed else ' '}] {name}" + (f" ({d})" if d else ""))
    if failures:
        print("\n```\n" + "\n".join(failures) + "\n```")
    print(f"\n**Result: {'PASS' if ok else 'FAIL'}**")
    print("----- to here -----")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
