#!/usr/bin/env python3
"""M7 hardware-in-the-loop test: the STM32CubeIDE example (STM32 HAL,
hard float) recorded on NUCLEO-F411RE and replayed on the PC, 5 of 5
runs exact.

Runs examples/stm32cubeide-nucleo-f411re (build/Debug/example.bin, or
build/Release with --release), the HAL program of docs/CUBEIDE.md: HAL
clock and GPIO setup, USART2 with interrupt-driven reception armed, TIM2
interrupts with an FP callback, HAL_Delay on SysTick. Backstep is added
with the few lines that guide lists. Each of 5 runs is recorded and sent
over the ST-LINK virtual COM port; this script replays each with
`backstep replay`.

Steps
  1. Build:  scripts/fetch-stm32cube.sh ;
             make -C examples/stm32cubeide-nucleo-f411re ;
             (cd host && cargo build --release)
  2. Flash:  copy examples/stm32cubeide-nucleo-f411re/build/Debug/example.bin
             onto the NODE_F411RE USB drive (or flash it from STM32CubeIDE).
  3. Run:    python3 scripts/hil/m7_cube_nucleo_f411re.py <serial-port>
  4. Press the black RESET button when asked; paste the report block.
     Then the same with build/Release and --release.

`--from-file <capture>` reads a saved console capture instead of a port
(scripts/qemu-nucleo-irq-smoke.py --cube runs both builds on QEMU's
netduinoplus2). `--sources-overall`: QEMU's STM32 timer model fires TIM2
mostly in the first run, so there the TIM2 interrupt is required over all
runs, and in every run on the board.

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
BANNER = "BACKSTEP-M7 NUCLEO-F411RE STM32CubeIDE HAL example"
RUNS = 5
SYSTICK, TIM2 = 15, 16 + 28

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
    parser.add_argument("--release", action="store_true", help="the Release build (-Os)")
    parser.add_argument("--elf", help="the ELF (default: the example's Debug or Release build)")
    parser.add_argument("--out-dir", default=".", help="where to save cube-run-<n>.bsr")
    parser.add_argument("--timeout", type=float, default=120.0)
    parser.add_argument("--sources-overall", action="store_true",
                        help="require TIM2 over all runs, not in each (QEMU)")
    args = parser.parse_args()
    config = "Release" if args.release else "Debug"
    elf = args.elf or str(ROOT / f"examples/stm32cubeide-nucleo-f411re/build/{config}/example.elf")
    if args.from_file:
        lines = [l.strip() for l in Path(args.from_file).read_text(errors="replace").splitlines()]
    elif args.port:
        m3.BANNER = BANNER
        lines = m3.read_port(args.port, args.timeout)
    else:
        parser.error("give a serial port or --from-file")

    results: list[tuple[str, bool, str]] = [("example banner received", BANNER in lines, "")]
    by_run = m4.runs(lines)
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    exact: list[int] = []
    failures: list[str] = []
    seen: dict[int, int] = {}
    no_timer: list[int] = []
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
        rec = out_dir / f"cube-run-{n}.bsr"
        rec.write_bytes(data)
        r = subprocess.run([args.backstep, "replay", elf, str(rec)], capture_output=True, text=True)
        summary = (r.stdout if r.returncode == 0 else r.stderr).strip().splitlines()
        if r.returncode != 0:
            failures.append(f"run {n}: {summary[0] if summary else f'exit {r.returncode}'}")
            continue
        exact.append(n)
        sources = [e[0] for e in m4.interrupts(data)]
        for s in sources:
            seen[s] = seen.get(s, 0) + 1
        if TIM2 not in sources:
            no_timer.append(n)

    results.append((f"{len(exact)} of {RUNS} runs of the {config} build replay exactly (every peripheral "
                    "load and interrupt, end registers and RAM CRC)", len(exact) == RUNS, ""))
    counts = f"SysTick {seen.get(SYSTICK, 0)}, TIM2 {seen.get(TIM2, 0)}"
    if args.sources_overall:
        results.append(("SysTick and TIM2 interrupted the recordings (over all runs: QEMU)",
                        SYSTICK in seen and TIM2 in seen, counts))
    else:
        results.append(("every run interrupted by SysTick and TIM2",
                        len(exact) == RUNS and not no_timer and SYSTICK in seen,
                        f"no TIM2 in runs {no_timer}" if no_timer else counts))
    results.append(("example verdict RESULT PASS", "RESULT PASS" in lines, ""))

    ok = all(passed for _, passed, _ in results)
    print("\n----- copy from here -----")
    print(f"### M7 hardware test: the STM32CubeIDE HAL example ({config}) on NUCLEO-F411RE, replayed on the PC")
    for name, passed, d in results:
        print(f"- [{'x' if passed else ' '}] {name}" + (f" ({d})" if d else ""))
    if failures:
        print("\n```\n" + "\n".join(failures) + "\n```")
    print(f"\n**Result: {'PASS' if ok else 'FAIL'}**")
    print("----- to here -----")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
