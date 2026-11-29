#!/usr/bin/env python3
"""Smoke-test the NUCLEO-F411RE interrupt record-and-replay image on QEMU
netduinoplus2 (STM32F405) before it reaches a board.

The image records 20 interrupt-driven runs and a crash run and sends each
recording over USART2 as hex. scripts/hil/m4_nucleo_f411re.py (the bench
script, here reading QEMU's USART2 capture) rebuilds and replays every one
with `backstep replay` on the nucleo-f411re memory map; all must replay
exactly, and the crash run must end in a HardFault and replay too.

QEMU runs with -icount so the run is reproducible. Its STM32 timer model
fires TIM3 and TIM4 mostly in the first run (see record_irq_hw.c), so the
three sources are required over all runs here, and in every run on the
board.

With --fpu the image is record_irq_hw_fp.elf (hard float, M7) and the
check is scripts/hil/m7_nucleo_f411re.py: the floating-point probe the
image prints first must equal firmware/common/fp_probe_expected.txt (on
QEMU's STM32F405 model, as on the board), then the same recording checks.

With --dma the image is record_dma_hw.elf and the check is
scripts/hil/m7_dma_nucleo_f411re.py --no-dma: QEMU's STM32F405 does not
model the DMA controller, so its transfers never complete, but the 10
recordings, with the loads from the registered DMA buffer trapped, must
replay exactly.

With --cube the image is the STM32CubeIDE HAL example
(examples/stm32cubeide-nucleo-f411re, its Debug or Release build) and the
check is scripts/hil/m7_cube_nucleo_f411re.py: 5 recordings of HAL code
replay exactly.

With --rtos the image is record_rtos_hw.elf (FreeRTOS, M8) and the check
is scripts/hil/m8_nucleo_f411re.py: 20 recordings made from a task.

With --flight the image is record_irq_hw_flight.elf (the flight recorder,
M9) and the check is scripts/hil/m9_nucleo_f411re.py --qemu: a recording
written after a reset from software, and one a reset cut short (QEMU has
no IWDG: the image resets itself), replay.

Usage: qemu-nucleo-irq-smoke.py --backstep <backstep> --elf <record_irq_hw.elf> [--fpu | --dma | --cube | --rtos | --flight]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--backstep", required=True)
    ap.add_argument("--elf", required=True)
    ap.add_argument("--timeout", type=float, default=300.0)
    ap.add_argument("--fpu", action="store_true", help="the hard-float image: check with the M7 script")
    ap.add_argument("--dma", action="store_true", help="the DMA image: check with the M7 DMA script")
    ap.add_argument("--cube", action="store_true", help="the CubeIDE HAL example: check with the M7 cube script")
    ap.add_argument("--rtos", action="store_true", help="the FreeRTOS image: check with the M8 script")
    ap.add_argument("--flight", action="store_true", help="the flight recorder image: check with the M9 script")
    args = ap.parse_args()
    backstep = str(Path(args.backstep).resolve())
    elf = Path(args.elf).resolve()
    with tempfile.TemporaryDirectory() as tmp:
        usart = Path(tmp) / "usart2.txt"
        qemu = subprocess.Popen(["qemu-system-arm", "-machine", "netduinoplus2", "-nographic",
                                 "-monitor", "none", "-serial", "null", "-serial", f"file:{usart}",
                                 "-icount", "shift=0", "-kernel", str(elf)],
                                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        # The Nucleo image has no way to exit QEMU: stop it once it is done.
        deadline = time.monotonic() + args.timeout
        try:
            while time.monotonic() < deadline:
                if usart.exists() and b"RESULT " in usart.read_bytes():
                    break
                time.sleep(0.5)
        finally:
            qemu.terminate()
            qemu.wait()
        extra: list[str] = []
        if args.dma:
            script, mode = "m7_dma_nucleo_f411re.py", "--no-dma"
        elif args.rtos:
            script, mode = "m8_nucleo_f411re.py", "--sources-overall"
        elif args.flight:
            script, mode = "m9_nucleo_f411re.py", "--qemu"
        elif args.cube:
            script, mode = "m7_cube_nucleo_f411re.py", "--sources-overall"
            extra = ["--release"] if "Release" in elf.parts else []
        else:
            script = "m7_nucleo_f411re.py" if args.fpu else "m4_nucleo_f411re.py"
            mode = "--sources-overall"
        r = subprocess.run([sys.executable, str(HERE / "hil" / script), "--from-file",
                            str(usart), "--backstep", backstep, "--elf", str(elf),
                            "--out-dir", tmp, mode, *extra], capture_output=True, text=True)
        print(r.stdout.strip())
        ok = r.returncode == 0
        if not ok:
            print(r.stderr.strip())
    print(f"qemu-nucleo-irq-smoke: {'PASS' if ok else 'FAIL'}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
