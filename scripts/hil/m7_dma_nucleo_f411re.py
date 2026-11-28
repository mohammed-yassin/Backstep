#!/usr/bin/env python3
"""M7 hardware-in-the-loop test: a buffer written by DMA on NUCLEO-F411RE,
recorded and replayed on the PC, 10 of 10 runs exact.

Runs firmware/build/nucleo-f411re/record_dma_hw.bin. In each of 10 runs
the board makes 16 transfers with DMA2 stream 0 (memory to memory: 32
words of TIM1's counter into the buffer g_dma, registered with
bs_record_dma_buffer()), reads the buffer while the transfer runs and
after it, with every kind of load, and takes SysTick interrupts that read
it too. It sends each recording over the ST-LINK virtual COM port as hex.
This script rebuilds each one and runs `backstep replay`: every load from
the buffer must come back from the recording at its place, and the end
registers and RAM checksum must equal the board's.

Steps
  1. Build:  make -C firmware ; (cd host && cargo build --release)
  2. Flash:  copy firmware/build/nucleo-f411re/record_dma_hw.bin onto the
             NODE_F411RE USB drive (or use probe-rs download).
  3. Run:    python3 scripts/hil/m7_dma_nucleo_f411re.py <serial-port>
  4. Press the black RESET button when asked (under a minute); paste the
     report block.

`--from-file <capture>` reads a saved console capture instead of a port.
`--no-dma` does not require the transfers to complete: QEMU's
netduinoplus2 does not model the DMA controller
(scripts/qemu-nucleo-irq-smoke.py --dma), so there only the recording and
replay of the trapped buffer loads are checked; and its SysTick model
interrupts only the first run, so interrupts are required over all runs
there, and in every run on the board.

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import importlib.util
import struct
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
BANNER = "BACKSTEP-M7 NUCLEO-F411RE DMA record and replay test"
RUNS = 10
ROUNDS = 16

_spec = importlib.util.spec_from_file_location("m3_nucleo", HERE / "m3_nucleo_f411re.py")
m3 = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(m3)  # type: ignore[union-attr]
_spec4 = importlib.util.spec_from_file_location("m4_nucleo", HERE / "m4_nucleo_f411re.py")
m4 = importlib.util.module_from_spec(_spec4)
_spec4.loader.exec_module(m4)  # type: ignore[union-attr]


def dma_loads(data: bytes) -> int:
    """How many recorded loads are from the recording's DMA buffers
    (format version 4: the DMAR chunk)."""
    if struct.unpack_from("<I", data, 4)[0] < 4:
        return 0
    pos, chunks = 16, {}
    for _ in range(struct.unpack_from("<I", data, 12)[0]):
        kind, length = data[pos:pos + 4], struct.unpack_from("<I", data, pos + 4)[0]
        chunks[kind] = data[pos + 8:pos + 8 + length]
        pos += 12 + length
    dmar, mmio = chunks.get(b"DMAR", b""), chunks.get(b"MMIO", b"")
    if len(dmar) < 4 or len(mmio) < 8:
        return 0
    regions = [struct.unpack_from("<2I", dmar, 4 + 8 * i)
               for i in range(struct.unpack_from("<I", dmar, 0)[0])]
    n = struct.unpack_from("<I", mmio, 0)[0]
    return sum(any(b <= struct.unpack_from("<I", mmio, 8 + 16 * i)[0] < b + s for b, s in regions)
               for i in range(n))


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("port", nargs="?", help="serial port of the Nucleo's ST-LINK VCP")
    parser.add_argument("--from-file", help="read a saved console capture instead of a port")
    parser.add_argument("--backstep", default=str(ROOT / "host/target/release/backstep"))
    parser.add_argument("--elf", default=str(ROOT / "firmware/build/nucleo-f411re/record_dma_hw.elf"))
    parser.add_argument("--out-dir", default=".", help="where to save dma-run-<n>.bsr")
    parser.add_argument("--timeout", type=float, default=300.0)
    parser.add_argument("--no-dma", action="store_true",
                        help="do not require the transfers to complete (QEMU has no DMA controller)")
    args = parser.parse_args()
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
    transfers = buffer_loads = interrupts = 0
    short: list[str] = []
    quiet: list[int] = []  # runs without an interrupt
    for n in range(1, RUNS + 1):
        block = by_run.get(n)
        if block is None:
            failures.append(f"run {n}: not received")
            continue
        stat = next((l for l in block if l.startswith("dma transfers ")), "")
        try:
            done = int(stat.split()[2])
        except (IndexError, ValueError):
            done = -1
        transfers += max(done, 0)
        if done != ROUNDS:
            short.append(f"run {n}: {done} of {ROUNDS}")
        if any(l.startswith("BSREC NONE") for l in block):
            failures.append(f"run {n}: the board could not record it (a log overflowed)")
            continue
        data, detail = m3.extract(block)
        if data is None:
            failures.append(f"run {n}: {detail}")
            continue
        rec = out_dir / f"dma-run-{n}.bsr"
        rec.write_bytes(data)
        loads = dma_loads(data)
        buffer_loads += loads
        irqs = len(m4.interrupts(data))
        interrupts += irqs
        if irqs == 0:
            quiet.append(n)
        r = subprocess.run([args.backstep, "replay", args.elf, str(rec)], capture_output=True, text=True)
        summary = (r.stdout if r.returncode == 0 else r.stderr).strip().splitlines()
        if r.returncode != 0:
            failures.append(f"run {n}: {summary[0] if summary else f'exit {r.returncode}'}")
            continue
        if loads == 0:
            failures.append(f"run {n}: no loads from the DMA buffer recorded")
            continue
        exact.append(n)

    results.append((f"{len(exact)} of {RUNS} runs replay exactly (every load from the DMA buffer, end "
                    "registers and RAM CRC)", len(exact) == RUNS,
                    f"{buffer_loads} loads from the DMA buffer"))
    if args.no_dma:
        results.append(("DMA transfers (not required: no DMA controller in QEMU)", True,
                        f"{transfers} completed"))
        results.append(("SysTick interrupted the recordings (over all runs: QEMU)", interrupts > 0,
                        f"{interrupts} interrupts"))
    else:
        results.append((f"every run completed its {ROUNDS} DMA transfers", not short and len(by_run) >= RUNS,
                        "; ".join(short) if short else f"{transfers} transfers"))
        results.append(("SysTick interrupted every run", len(exact) == RUNS and not quiet,
                        f"no interrupt in runs {quiet}" if quiet else f"{interrupts} interrupts"))
    results.append(("firmware verdict RESULT PASS", "RESULT PASS" in lines, ""))

    ok = all(passed for _, passed, _ in results)
    print("\n----- copy from here -----")
    print("### M7 hardware test: a DMA buffer recorded on NUCLEO-F411RE, replayed on the PC")
    for name, passed, d in results:
        print(f"- [{'x' if passed else ' '}] {name}" + (f" ({d})" if d else ""))
    if failures:
        print("\n```\n" + "\n".join(failures) + "\n```")
    print(f"\n**Result: {'PASS' if ok else 'FAIL'}**")
    print("----- to here -----")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
