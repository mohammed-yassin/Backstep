#!/usr/bin/env python3
"""Self-test for the hardware-in-the-loop scripts, run in CI without a board.

A pseudo-terminal stands in for the Nucleo's virtual COM port and replays
the serial output real firmware would produce, so the HIL script's parsing
and verdict logic is tested before anyone relies on it at the bench.

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import os
import pty
import subprocess
import sys
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
M0 = HERE / "m0_nucleo_f411re.py"
M1 = HERE / "m1_nucleo_f411re.py"
M2 = HERE / "m2_nucleo_f411re.py"
M3 = HERE / "m3_nucleo_f411re.py"
M4 = HERE / "m4_nucleo_f411re.py"
M7 = HERE / "m7_nucleo_f411re.py"
M7_DMA = HERE / "m7_dma_nucleo_f411re.py"
M7_CUBE = HERE / "m7_cube_nucleo_f411re.py"
M8 = HERE / "m8_nucleo_f411re.py"
M9 = HERE / "m9_nucleo_f411re.py"
EXPECTED_FP = HERE.parents[1] / "firmware/common/fp_probe_expected.txt"


def fake_recording(sources: list[int], nested: int) -> bytes:
    """A minimal recording with an IRQS chunk (enough for the M4 script's
    statistics; the replay itself is a stub here)."""
    import struct
    import zlib
    events = b""
    for i, exc in enumerate(sources):
        words = [exc] + [0] * 16 + [0x01000000 | (15 if i < nested else 0), 0, 0]
        events += struct.pack("<20I", *words)
    payload = struct.pack("<3I", len(sources), 0, 0x20020000) + events
    body = struct.pack("<4I", 0x43525342, 2, 16, 1) + b"IRQS" + struct.pack("<I", len(payload)) + payload
    body += struct.pack("<I", zlib.crc32(payload))
    return body + struct.pack("<I", zlib.crc32(body))


def m4_console(runs: int = 20, sources=(15, 45, 46), crash: bool = True, damage_run: int = 0,
               none_run: int = 0) -> list[str]:
    import zlib
    lines = ["BACKSTEP-M4 NUCLEO-F411RE interrupt record and replay test"]
    for n in range(1, runs + 2):
        lines.append(f"BSREC RUN {n}")
        if n == runs + 1:
            if not crash:
                break
            lines.append("crash at 0x08001000 reason 3")
        if n == none_run:
            lines.append("BSREC NONE loads 3000 dropped 952 interrupts 151")
            continue
        data = fake_recording(list(sources) * 2, 1)
        hexed = data.hex().upper()
        block = [hexed[i:i + 64] for i in range(0, len(hexed), 64)]
        if n == damage_run:
            block[1] = ("1" if block[1][0] != "1" else "2") + block[1][1:]
        lines += [f"BSREC BEGIN {len(data)}", *block, f"BSREC END 0x{zlib.crc32(data):08X}"]
    lines += ["PASS 20 recordings complete", "PASS crash recording complete" if crash else
              "FAIL crash recording complete", "RESULT PASS" if crash else "RESULT FAIL"]
    return lines


def m7_console(probe: list[str] | None = None, count_delta: int = 0, **m4_args) -> list[str]:
    """The hard-float image's console: the M4 runs, with the FP probe
    before the crash run (QEMU's output unless `probe` is given)."""
    if probe is None:
        probe = EXPECTED_FP.read_text().splitlines()
    lines = m4_console(**m4_args)
    at = lines.index("BSREC RUN 21") if "BSREC RUN 21" in lines else len(lines) - 3
    block = ["FPPROBE BEGIN", *probe, f"FPPROBE END {len(probe) + count_delta}"]
    return lines[:at] + block + lines[at:]


def fake_dma_recording(dma_loads: int, irqs: int) -> bytes:
    """A minimal version 4 recording: MMIO events (dma_loads of them in the
    DMA buffer), IRQS (21-word events) and DMAR."""
    import struct
    import zlib
    base = 0x20000200
    events = [(base + 4 * (i % 64), i, 0x08000100, 4) for i in range(dma_loads)]
    events.append((0x40026400, 0x20, 0x08000200, 4))  # a peripheral load
    mmio = struct.pack("<2I", len(events), 0) + b"".join(struct.pack("<4I", *e) for e in events)
    irq = struct.pack("<3I", irqs, 0, 0x20020000) + b"".join(
        struct.pack("<21I", 15, *([0] * 16), 0x01000000, 0, 0, 0xFFFFFFFF) for _ in range(irqs))
    dmar = struct.pack("<3I", 1, base, 256)
    parts = [(b"MMIO", mmio), (b"IRQS", irq), (b"DMAR", dmar)]
    body = struct.pack("<4I", 0x43525342, 4, 16, len(parts))
    for kind, payload in parts:
        body += kind + struct.pack("<I", len(payload)) + payload + struct.pack("<I", zlib.crc32(payload))
    return body + struct.pack("<I", zlib.crc32(body))


def m7_dma_console(runs: int = 10, transfers: int = 16, short_run: int = 0, quiet_run: int = 0,
                   none_run: int = 0, no_dma_run: int = 0) -> list[str]:
    import zlib
    lines = ["BACKSTEP-M7 NUCLEO-F411RE DMA record and replay test", "PASS DMA buffer registered"]
    for n in range(1, runs + 1):
        done = transfers - 3 if n == short_run else transfers
        lines += [f"BSREC RUN {n}", f"dma transfers {done} of 16 polls 40"]
        if n == none_run:
            lines.append("BSREC NONE loads 5000 dropped 904 interrupts 40")
            continue
        data = fake_dma_recording(0 if n == no_dma_run else 30, 0 if n == quiet_run else 5)
        hexed = data.hex().upper()
        block = [hexed[i:i + 64] for i in range(0, len(hexed), 64)]
        lines += [f"BSREC BEGIN {len(data)}", *block, f"BSREC END 0x{zlib.crc32(data):08X}"]
    lines += ["PASS every run recorded", "RESULT PASS"]
    return lines


def m7_cube_console(runs: int = 5, no_timer_run: int = 0, none_run: int = 0) -> list[str]:
    import zlib
    lines = ["BACKSTEP-M7 NUCLEO-F411RE STM32CubeIDE HAL example"]
    for n in range(1, runs + 1):
        lines.append(f"BSREC RUN {n}")
        if n == none_run:
            lines.append("BSREC NONE loads 1100 dropped 76 interrupts 30")
            continue
        data = fake_recording([15] if n == no_timer_run else [15, 44], 0)
        hexed = data.hex().upper()
        block = [hexed[i:i + 64] for i in range(0, len(hexed), 64)]
        lines += [f"BSREC BEGIN {len(data)}", *block, f"BSREC END 0x{zlib.crc32(data):08X}"]
    lines += ["PASS every run recorded", "RESULT PASS"]
    return lines


def fake_rtos_recording(sources: list[int]) -> bytes:
    """Interrupt events in thread mode (tasks): xPSR without an exception."""
    import struct
    import zlib
    events = b"".join(struct.pack("<20I", exc, *([0] * 16), 0x01000000, 0, 0) for exc in sources)
    payload = struct.pack("<3I", len(sources), 0, 0x20020000) + events
    body = struct.pack("<4I", 0x43525342, 2, 16, 1) + b"IRQS" + struct.pack("<I", len(payload)) + payload
    body += struct.pack("<I", zlib.crc32(payload))
    return body + struct.pack("<I", zlib.crc32(body))


def m8_console(runs: int = 20, no_timer_run: int = 0, none_run: int = 0) -> list[str]:
    import zlib
    lines = ["BACKSTEP-M8 NUCLEO-F411RE FreeRTOS record and replay test"]
    for n in range(1, runs + 1):
        lines.append(f"BSREC RUN {n}")
        if n == none_run:
            lines.append("BSREC NONE loads 900 dropped 132 interrupts 40")
            continue
        data = fake_rtos_recording([15, 15] if n == no_timer_run else [15, 45, 15])
        hexed = data.hex().upper()
        block = [hexed[i:i + 64] for i in range(0, len(hexed), 64)]
        lines += [f"BSREC BEGIN {len(data)}", *block, f"BSREC END 0x{zlib.crc32(data):08X}"]
    lines += ["rtos: interrupts 300", "PASS 20 recordings complete", "PASS the TIM3 interrupt ran", "RESULT PASS"]
    return lines


def m9_console(stop: bool = True, watchdog_version: int = 5, iwdg: bool = True, ring: int = 263000,
               checkpoint: int = 50000) -> list[str]:
    """The flight recorder test's console: costs, the stopped recording
    (format 4), the watchdog one (format watchdog_version)."""
    import struct
    import zlib

    def block(run: int, version: int) -> list[str]:
        data = struct.pack("<4I", 0x43525342, version, 16, 7) + bytes(range(64)) * 4
        hexed = data.hex().upper()
        return [f"BSREC RUN {run}", "flight: checkpoints 17 segments 4 evicted 13 loads 187 interrupts 126",
                f"BSREC BEGIN {len(data)}", *[hexed[i:i + 64] for i in range(0, len(hexed), 64)],
                f"BSREC END 0x{zlib.crc32(data):08X}"]
    lines = ["BACKSTEP-M9 NUCLEO-F411RE flight recorder test",
             f"MEASURE flight_cycles_per_1000_loads untrapped=2000 log=262000 ring={ring}",
             f"MEASURE flight_checkpoint_cycles max={checkpoint} ram_bytes=4396 packed=320",
             "resetting", "BOOT after the stop and a software reset, RCC_CSR 0x14000000"]
    lines += block(1, 4) if stop else ["BSREC RUN 1", "BSREC NONE no recording survived the reset"]
    lines += ["watchdog run: the IWDG resets the chip in 100 ms"]
    if not iwdg:
        lines.append("WATCHDOG FALLBACK: no IWDG reset after 1 s, resetting from software")
    lines.append(f"BOOT after the watchdog run, RCC_CSR 0x{0x24000000 if iwdg else 0x14000000:08X} "
                 f"IWDG RESET {'yes' if iwdg else 'no'}")
    lines += block(2, watchdog_version)
    return lines + ["PASS flight recorder test complete", "RESULT PASS"]


def fake_board(master_fd: int, lines: list[str], period_s: float) -> None:
    time.sleep(0.5)  # give the script time to open the port
    for line in lines:
        os.write(master_fd, (line + "\r\n").encode())
        time.sleep(period_s)


def run_case(name: str, lines: list[str], period_s: float, led: str, expect_ok: bool,
             script: Path = M0, extra: list[str] | None = None) -> bool:
    master, slave = pty.openpty()
    port = os.ttyname(slave)
    feeder = threading.Thread(target=fake_board, args=(master, lines, period_s), daemon=True)
    feeder.start()
    proc = subprocess.run(
        [sys.executable, str(script), port, "--timeout", "15", *(extra or [])],
        input=led + "\n", capture_output=True, text=True, timeout=30,
    )
    os.close(master)
    os.close(slave)
    ok = (proc.returncode == 0) == expect_ok
    print(f"{'PASS' if ok else 'FAIL'} {name} (exit {proc.returncode})")
    if not ok:
        print(proc.stdout, proc.stderr)
    return ok


def main() -> int:
    good = ["BACKSTEP-M0 NUCLEO-F411RE blinky recorder=0.1.0 crc=CBF43926"] + [
        f"BACKSTEP-M0 alive {n}" for n in range(1, 6)
    ]
    bad_crc = ["BACKSTEP-M0 NUCLEO-F411RE blinky recorder=0.1.0 crc=DEADBEEF"] + good[1:]
    gap = good[:3] + ["BACKSTEP-M0 alive 4", "BACKSTEP-M0 alive 5", "BACKSTEP-M0 alive 6"]
    cases = [
        ("healthy board passes", good, 1.0, "y", True),
        ("LED not blinking fails", good, 1.0, "n", False),
        ("wrong CRC fails", bad_crc, 1.0, "y", False),
        ("clock 20% fast fails", good, 0.8, "y", False),
        ("missing heartbeat fails", gap, 1.0, "y", False),
        ("silent board fails", [], 1.0, "y", False),
    ]
    results = [run_case(*case) for case in cases]

    m1_good = [
        "BACKSTEP-M1 NUCLEO-F411RE MPU trap test",
        "PASS GPIOB_AFRH holds test pattern",
        "PASS ldr.n imm5",
        "PASS   ...logged once with address and size",
        "MEASURE cycles_per_1000_loads trapped=260000 plain=5000 "
        "extra_cycles_per_trapped_load=255",
        "PASS DWT cycle counter works",
        "RESULT PASS",
    ]
    m1_fail = m1_good[:2] + ["FAIL ldr.n imm5", "     got 0x0 want 0x8A6B4C2D"] + m1_good[3:-1] + ["RESULT FAIL"]
    m1_absurd = [l.replace("extra_cycles_per_trapped_load=255",
                           "extra_cycles_per_trapped_load=9") for l in m1_good]
    m1_cases = [
        ("m1: healthy board passes", m1_good, 0.05, "", True),
        ("m1: one failing check fails", m1_fail, 0.05, "", False),
        ("m1: implausible cycle count fails", m1_absurd, 0.05, "", False),
        ("m1: no RESULT line fails", m1_good[:-1], 0.05, "", False),
        ("m1: silent board fails", [], 0.05, "", False),
    ]
    results += [run_case(*case, script=M1) for case in m1_cases]

    m2_good = [
        "BACKSTEP-M2 NUCLEO-F411RE exclusive monitor test",
        "PASS ldrex A; strex A succeeds",
        "PASS   ...and stores",
        "PASS ldrex A; clrex; strex A fails",
        "PASS   ...and does not store",
        "MEASURE excl other_address status=0",
        "MEASURE excl other_size status=0",
        "MEASURE excl plain_store status=0",
        "PASS PendSV taken between ldrex and strex",
        "MEASURE excl exception status=1",
        "RESULT PASS",
    ]
    m2_fail = [l.replace("PASS ldrex A; clrex", "FAIL ldrex A; clrex") for l in m2_good[:-1]] + ["RESULT FAIL"]
    m2_missing = [l for l in m2_good if "plain_store" not in l]
    m2_cases = [
        ("m2: healthy board passes", m2_good, 0.05, "", True),
        ("m2: failed required check fails", m2_fail, 0.05, "", False),
        ("m2: missing measurement fails", m2_missing, 0.05, "", False),
        ("m2: silent board fails", [], 0.05, "", False),
    ]
    results += [run_case(*case, script=M2) for case in m2_cases]

    # M3: the board sends a recording as hex; a stub stands in for
    # `backstep replay` (its exit status is the replay verdict).
    import tempfile
    import zlib
    with tempfile.TemporaryDirectory() as tmp:
        stubs = {}
        for name, code in (("ok", 0), ("diverged", 1)):
            stub = Path(tmp) / f"backstep-{name}"
            stub.write_text(f"#!{sys.executable}\nimport sys\nprint('replay: stub')\nsys.exit({code})\n")
            stub.chmod(0o755)
            stubs[name] = stub
        payload = bytes(range(256)) * 3
        hexed = payload.hex().upper()
        block = [hexed[i:i + 64] for i in range(0, len(hexed), 64)]
        m3_good = ["BACKSTEP-M3 NUCLEO-F411RE record and replay test", "PASS recording complete",
                   f"BSREC BEGIN {len(payload)}", *block, f"BSREC END 0x{zlib.crc32(payload):08X}",
                   "RESULT PASS"]
        m3_damaged = [l.replace("00010203", "00010213") for l in m3_good]
        m3_cut = [l for l in m3_good if not l.startswith("BSREC END")]
        out = ["--out", str(Path(tmp) / "recording.bsr"), "--elf", "unused.elf"]
        m3_cases = [
            ("m3: healthy board and replay passes", m3_good, 0.02, "", True, stubs["ok"]),
            ("m3: replay divergence fails", m3_good, 0.02, "", False, stubs["diverged"]),
            ("m3: damaged transfer fails", m3_damaged, 0.02, "", False, stubs["ok"]),
            ("m3: missing end of block fails", m3_cut, 0.02, "", False, stubs["ok"]),
            ("m3: silent board fails", [], 0.02, "", False, stubs["ok"]),
        ]
        for name, lines, period, led, expect, stub in m3_cases:
            results.append(run_case(name, lines, period, led, expect, script=M3,
                                    extra=out + ["--backstep", str(stub)]))

        # M4: 20 runs and a crash run, each a recording with interrupts.
        diverge7 = Path(tmp) / "backstep-diverge7"
        diverge7.write_text(f"#!{sys.executable}\nimport sys\nbad = 'run-7.' in sys.argv[3]\n"
                            "print('replay: stub') if not bad else print('replay: diverged', file=sys.stderr)\n"
                            "sys.exit(1 if bad else 0)\n")
        diverge7.chmod(0o755)
        out4 = ["--out-dir", str(Path(tmp) / "m4"), "--elf", "unused.elf"]
        m4_cases = [
            ("m4: healthy board, 20 runs and a crash replay, passes", m4_console(), True, stubs["ok"], []),
            ("m4: one run diverging fails", m4_console(), False, diverge7, []),
            ("m4: a run the board could not record fails", m4_console(none_run=12), False, stubs["ok"], []),
            ("m4: a damaged transfer fails", m4_console(damage_run=5), False, stubs["ok"], []),
            ("m4: a run without TIM4 fails on the board", m4_console(sources=(15, 45)), False, stubs["ok"], []),
            ("m4: ...and also overall (QEMU mode)", m4_console(sources=(15, 45)), False, stubs["ok"],
             ["--sources-overall"]),
            ("m4: no crash fails", m4_console(crash=False), False, stubs["ok"], []),
            ("m4: only 19 runs fails", m4_console(runs=19), False, stubs["ok"], []),
            ("m4: silent board fails", [], False, stubs["ok"], []),
        ]
        for name, lines, expect, stub, more in m4_cases:
            results.append(run_case(name, lines, 0.002, "", expect, script=M4,
                                    extra=out4 + ["--backstep", str(stub)] + more))

        # M7: the FP probe against the expected file, then the M4 checks.
        probe = EXPECTED_FP.read_text().splitlines()
        wrong_fp = [l.replace(" 7F800000 ", " 7F800001 ", 1) if i == 2 else l for i, l in enumerate(probe)]
        wrong_fpx = [l[:-8] + "3F800000" if l.startswith("FPX immediate-stacking-s0") else l for l in probe]
        assert wrong_fp != probe and wrong_fpx != probe
        out7 = ["--out-dir", str(Path(tmp) / "m7"), "--elf", "unused.elf"]
        m7_cases = [
            ("m7: healthy board, probe equal and 21 recordings replay, passes", m7_console(), True, stubs["ok"]),
            ("m7: one arithmetic result differing fails", m7_console(wrong_fp), False, stubs["ok"]),
            ("m7: one implementation-defined behaviour differing fails", m7_console(wrong_fpx), False,
             stubs["ok"]),
            ("m7: a probe line lost fails", m7_console(probe[:100] + probe[101:], 1), False, stubs["ok"]),
            ("m7: FPU disabled fails", m7_console(["FPX fpu-disabled 00000000"]), False, stubs["ok"]),
            ("m7: the integer-only image (no probe) fails", m4_console(), False, stubs["ok"]),
            ("m7: one run diverging fails", m7_console(), False, diverge7),
            ("m7: silent board fails", [], False, stubs["ok"]),
        ]
        for name, lines, expect, stub in m7_cases:
            results.append(run_case(name, lines, 0.0005, "", expect, script=M7,
                                    extra=out7 + ["--backstep", str(stub)]))

        # M7 DMA: 10 runs, each a recording with loads from the DMA buffer.
        diverge4 = Path(tmp) / "backstep-diverge4"
        diverge4.write_text(f"#!{sys.executable}\nimport sys\nbad = 'run-4.' in sys.argv[3]\n"
                            "print('replay: stub') if not bad else print('replay: diverged', file=sys.stderr)\n"
                            "sys.exit(1 if bad else 0)\n")
        diverge4.chmod(0o755)
        out_dma = ["--out-dir", str(Path(tmp) / "m7dma"), "--elf", "unused.elf"]
        dma_cases = [
            ("m7 dma: healthy board, 10 runs replay, passes", m7_dma_console(), True, stubs["ok"], []),
            ("m7 dma: one run diverging fails", m7_dma_console(), False, diverge4, []),
            ("m7 dma: a run with missing transfers fails", m7_dma_console(short_run=6), False, stubs["ok"], []),
            ("m7 dma: ...but not without a DMA controller (QEMU)", m7_dma_console(short_run=6), True,
             stubs["ok"], ["--no-dma"]),
            ("m7 dma: a run without interrupts fails on the board", m7_dma_console(quiet_run=3), False,
             stubs["ok"], []),
            ("m7 dma: ...but not over all runs (QEMU)", m7_dma_console(quiet_run=3), True, stubs["ok"],
             ["--no-dma"]),
            ("m7 dma: a run without loads from the buffer fails", m7_dma_console(no_dma_run=2), False,
             stubs["ok"], []),
            ("m7 dma: a run the board could not record fails", m7_dma_console(none_run=8), False,
             stubs["ok"], []),
            ("m7 dma: only 9 runs fails", m7_dma_console(runs=9), False, stubs["ok"], []),
            ("m7 dma: silent board fails", [], False, stubs["ok"], []),
        ]
        for name, lines, expect, stub, more in dma_cases:
            results.append(run_case(name, lines, 0.002, "", expect, script=M7_DMA,
                                    extra=out_dma + ["--backstep", str(stub)] + more))

        # M7 CubeIDE example: 5 runs of HAL code.
        out_cube = ["--out-dir", str(Path(tmp) / "m7cube"), "--elf", "unused.elf"]
        cube_cases = [
            ("m7 cube: healthy board, 5 runs replay, passes", m7_cube_console(), True, stubs["ok"], []),
            ("m7 cube: one run diverging fails", m7_cube_console(), False, diverge4, []),
            ("m7 cube: a run without TIM2 fails on the board", m7_cube_console(no_timer_run=2), False,
             stubs["ok"], []),
            ("m7 cube: ...but not over all runs (QEMU)", m7_cube_console(no_timer_run=2), True, stubs["ok"],
             ["--sources-overall"]),
            ("m7 cube: a run the board could not record fails", m7_cube_console(none_run=3), False,
             stubs["ok"], []),
            ("m7 cube: only 4 runs fails", m7_cube_console(runs=4), False, stubs["ok"], []),
            ("m7 cube: silent board fails", [], False, stubs["ok"], []),
        ]
        for name, lines, expect, stub, more in cube_cases:
            results.append(run_case(name, lines, 0.002, "", expect, script=M7_CUBE,
                                    extra=out_cube + ["--backstep", str(stub)] + more))

        # M8: FreeRTOS, 20 runs recorded from a task.
        out_m8 = ["--out-dir", str(Path(tmp) / "m8"), "--elf", "unused.elf"]
        m8_cases = [
            ("m8: healthy board, 20 runs replay, passes", m8_console(), True, stubs["ok"], []),
            ("m8: one run diverging fails", m8_console(), False, diverge4, []),
            ("m8: a run without TIM3 fails on the board", m8_console(no_timer_run=9), False, stubs["ok"], []),
            ("m8: ...but not over all runs (QEMU)", m8_console(no_timer_run=9), True, stubs["ok"],
             ["--sources-overall"]),
            ("m8: a run the board could not record fails", m8_console(none_run=5), False, stubs["ok"], []),
            ("m8: only 19 runs fails", m8_console(runs=19), False, stubs["ok"], []),
            ("m8: silent board fails", [], False, stubs["ok"], []),
        ]
        for name, lines, expect, stub, more in m8_cases:
            results.append(run_case(name, lines, 0.002, "", expect, script=M8,
                                    extra=out_m8 + ["--backstep", str(stub)] + more))

        # M9: the flight recorder across a reset and a watchdog reset. The
        # stub replays like backstep: a closed end for the stopped
        # recording, an open end for the watchdog one.
        m9_stub = Path(tmp) / "backstep-m9"
        m9_stub.write_text(f"#!{sys.executable}\nimport sys\n"
                           "print('replay: open end' if 'watchdog' in sys.argv[-1] "
                           "else 'replay: end state matches the recording')\nprint('replay: PASS')\n")
        m9_stub.chmod(0o755)
        out_m9 = ["--out-dir", str(Path(tmp) / "m9"), "--elf", "unused.elf"]
        m9_cases = [
            ("m9: healthy board, both recordings replay, passes", m9_console(), True, m9_stub, []),
            ("m9: a replay diverging fails", m9_console(), False, stubs["diverged"], []),
            ("m9: no recording after the reset fails", m9_console(stop=False), False, m9_stub, []),
            ("m9: a watchdog recording without an open end fails", m9_console(watchdog_version=4), False,
             m9_stub, []),
            ("m9: no IWDG reset (the fallback) fails on the board", m9_console(iwdg=False), False, m9_stub, []),
            ("m9: ...but not on QEMU", m9_console(iwdg=False), True, m9_stub, ["--qemu"]),
            ("m9: a ring 10% slower than the log fails", m9_console(ring=290000), False, m9_stub, []),
            ("m9: a checkpoint over 20 cycles per byte fails", m9_console(checkpoint=100000), False,
             m9_stub, []),
            ("m9: silent board fails", [], False, m9_stub, []),
        ]
        for name, lines, expect, stub, more in m9_cases:
            results.append(run_case(name, lines, 0.002, "", expect, script=M9,
                                    extra=out_m9 + ["--backstep", str(stub)] + more))
    print(f"hil script self-test: {sum(results)}/{len(results)} cases correct")
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
