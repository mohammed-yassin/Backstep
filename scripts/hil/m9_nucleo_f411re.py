#!/usr/bin/env python3
"""M9 hardware-in-the-loop test: the flight recorder on NUCLEO-F411RE, its
recordings surviving a reset and a watchdog reset, replayed on the PC.

Runs firmware/build/nucleo-f411re/record_irq_hw_flight.bin: the M4 work
(SysTick, TIM3 and TIM4 nesting at random rates, timer polling) under the
flight recorder, across two resets (record_irq_hw_flight.h):

  1. The cost of a trapped load (plain log and ring) and of a checkpoint,
     with the DWT cycle counter (that recording is not kept).
  2. A stretch the history wraps in, ended by bs_flight_stop(), then a
     reset from software. After the restart the board sends the recording
     (BSREC RUN 1): it must replay exactly, end state included.
  3. A stretch with the independent watchdog started and never fed: the
     IWDG resets the chip in the middle of it. After the restart the board
     sends what the recorder kept (BSREC RUN 2): an open end (format
     version 5) that must replay every recorded event; RCC_CSR must say
     the IWDG reset the chip.

Steps
  1. Build:  make -C firmware ; (cd host && cargo build --release)
  2. Flash:  copy firmware/build/nucleo-f411re/record_irq_hw_flight.bin
             onto the NODE_F411RE USB drive (or use probe-rs download).
  3. Run:    python3 scripts/hil/m9_nucleo_f411re.py <serial-port>
  4. Press the black RESET button when asked (a few seconds); paste the
     report block.

`--from-file <capture>` reads a saved console capture instead of a port.
`--qemu`: QEMU's netduinoplus2 (scripts/qemu-nucleo-irq-smoke.py --flight)
has neither the DWT cycle counter nor an IWDG, so the costs are not
checked and the image's fallback (a reset from software after a second)
stands in for the watchdog.

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import importlib.util
import re
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BANNER = "BACKSTEP-M9 NUCLEO-F411RE flight recorder test"
# A trapped load in ring mode may cost at most 5% more than in a plain log
# (ADR 0016); a checkpoint at most this many cycles per byte of RAM.
RING_RATIO = 1.05
CHECKPOINT_CYCLES_PER_BYTE = 20
RAM_BUDGET = 40960

_spec = importlib.util.spec_from_file_location("m3_nucleo", HERE / "m3_nucleo_f411re.py")
m3 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(m3)  # type: ignore[union-attr]
_spec4 = importlib.util.spec_from_file_location("m4_nucleo", HERE / "m4_nucleo_f411re.py")
m4 = importlib.util.module_from_spec(_spec4)
_spec4.loader.exec_module(m4)  # type: ignore[union-attr]


def measure(lines: list[str], name: str) -> dict[str, int]:
    for line in lines:
        if line.startswith(f"MEASURE {name} "):
            return {k: int(v) for k, v in re.findall(r"(\w+)=(\d+)", line)}
    return {}


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("port", nargs="?", help="serial port of the Nucleo's ST-LINK VCP")
    parser.add_argument("--from-file", help="read a saved console capture instead of a port")
    parser.add_argument("--backstep", default=str(ROOT / "host/target/release/backstep"))
    parser.add_argument("--elf", default=str(ROOT / "firmware/build/nucleo-f411re/record_irq_hw_flight.elf"))
    parser.add_argument("--out-dir", default=".", help="where to save flight-stop.bsr, flight-watchdog.bsr")
    parser.add_argument("--timeout", type=float, default=120.0)
    parser.add_argument("--qemu", action="store_true", help="no DWT and no IWDG (QEMU)")
    args = parser.parse_args()
    if args.from_file:
        lines = [l.strip() for l in Path(args.from_file).read_text(errors="replace").splitlines()]
    elif args.port:
        m3.BANNER = BANNER
        lines = m3.read_port(args.port, args.timeout)
    else:
        parser.error("give a serial port or --from-file")

    results: list[tuple[str, bool, str]] = [("test banner received", BANNER in lines, "")]
    loads = measure(lines, "flight_cycles_per_1000_loads")
    cp = measure(lines, "flight_checkpoint_cycles")
    if args.qemu:
        results.append(("costs measured (not checked: QEMU has no DWT)", bool(loads) and bool(cp), ""))
    else:
        ok = loads.get("log", 0) > loads.get("untrapped", 0) > 0 and \
            loads.get("ring", 0) <= loads.get("log", 0) * RING_RATIO
        results.append((f"a trapped load costs at most {RING_RATIO:.2f} times as much in the ring as in a "
                        "plain log", ok,
                        f"cycles per 1000 loads: untrapped {loads.get('untrapped')}, log "
                        f"{loads.get('log')}, ring {loads.get('ring')}"))
        per_byte = cp.get("max", 0) / cp["ram_bytes"] if cp.get("ram_bytes") else 0.0
        results.append((f"a checkpoint costs at most {CHECKPOINT_CYCLES_PER_BYTE} cycles per byte of RAM",
                        0 < per_byte <= CHECKPOINT_CYCLES_PER_BYTE,
                        f"{cp.get('max')} cycles for {cp.get('ram_bytes')} bytes, packed into "
                        f"{cp.get('packed')}: {per_byte:.1f} per byte"))

    by_run = m4.runs(lines)
    out_dir = Path(args.out_dir)
    out_dir.mkdir(parents=True, exist_ok=True)
    for run, name, what, expect in ((1, "stop", "the stopped recording, written after a reset from "
                                     "software, replays exactly (end state included)", "end state matches"),
                                    (2, "watchdog", "the recording the watchdog reset cut short is recovered "
                                     "(an open end) and replays every recorded event", "open end")):
        block = by_run.get(run)
        detail = ""
        ok = False
        if block is None:
            detail = "not received"
        elif any(l.startswith("BSREC NONE") for l in block):
            detail = next(l for l in block if l.startswith("BSREC NONE"))
        else:
            data, detail = m3.extract(block)
            if data is not None:
                rec = out_dir / f"flight-{name}.bsr"
                rec.write_bytes(data)
                version = int.from_bytes(data[4:8], "little")
                r = subprocess.run([args.backstep, "replay", args.elf, str(rec)], capture_output=True, text=True)
                out = (r.stdout + r.stderr).strip().splitlines()
                ok = r.returncode == 0 and any(expect in l for l in out) and version == (5 if run == 2 else 4)
                status = next((l for l in block if l.startswith("flight: ")), "")
                detail = (f"format version {version}; {status[8:]}" if ok
                          else (out[-2] if len(out) > 1 else (out[0] if out else f"exit {r.returncode}")))
        results.append((what, ok, detail))
    iwdg = any("IWDG RESET yes" in l for l in lines)
    fallback = any(l.startswith("WATCHDOG FALLBACK") for l in lines)
    if args.qemu:
        results.append(("the watchdog run was reset (QEMU: by the image's fallback)", iwdg or fallback, ""))
    else:
        results.append(("the IWDG reset the chip (RCC_CSR IWDGRSTF)", iwdg and not fallback,
                        "the image's fallback reset it instead" if fallback else ""))
    map_file = Path(args.elf).with_suffix(".map")
    if map_file.exists():
        r = subprocess.run([sys.executable, str(ROOT / "scripts/ram-budget.py"), str(map_file),
                            "--budget", str(RAM_BUDGET)], capture_output=True, text=True)
        results.append((f"the recorder's RAM, from the linker map, within {RAM_BUDGET} bytes",
                        r.returncode == 0, r.stdout.strip().splitlines()[-1] if r.stdout.strip() else ""))
    results.append(("firmware verdict RESULT PASS", "RESULT PASS" in lines, ""))

    ok = all(passed for _, passed, _ in results)
    print("\n----- copy from here -----")
    print("### M9 hardware test: the flight recorder on NUCLEO-F411RE, across a reset and a watchdog reset")
    for name, passed, d in results:
        print(f"- [{'x' if passed else ' '}] {name}" + (f" ({d})" if d else ""))
    print(f"\n**Result: {'PASS' if ok else 'FAIL'}**")
    print("----- to here -----")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
