#!/usr/bin/env python3
"""DMA replay test (M7): recordings of a program whose buffer is written
behind the CPU's back replay exactly.

QEMU's mps2-an386 has no DMA controller, so this script plays one. It
attaches to QEMU's GDB stub while firmware/targets/qemu-mps2-an386/
replay_dma_test.c runs and, at random moments, stops the machine, writes
new data and then a new sequence number into the program's DMA buffer
(g_dma), and lets it continue: like a DMA transfer, the writes land
between two instructions and the CPU does not see them happen. The
program registers g_dma with bs_record_dma_buffer(), so the recorder traps
the CPU's accesses to it and logs the loads.

Checks:
  1. every run (default 10) delivers all its updates, and its recording
     replays exactly (`backstep replay`: every load, the end registers and
     the RAM checksum);
  2. the recordings hold loads from the DMA buffer, and `backstep inspect`
     lists the buffer;
  3. changing one recorded DMA load (re-signed) makes replay fail, for
     each of 20 loads tried;
  4. without the DMAR chunk (the file rewritten as format version 3),
     replay fails: the DMA data is not in memory.

Usage: replay-dma-test.py --backstep <backstep> --elf <replay_dma_test.elf> [--runs N]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import random
import re
import socket
import struct
import subprocess
import sys
import tempfile
import threading
import time
import zlib
from pathlib import Path

DMA_WORDS = 64
DATA_WORDS = range(1, 56)  # words the "DMA" writes; 0 is the sequence number


def symbol(elf: Path, name: str) -> int:
    out = subprocess.run(["arm-none-eabi-nm", str(elf)], capture_output=True, text=True,
                         check=True).stdout
    for line in out.splitlines():
        parts = line.split()
        if len(parts) == 3 and parts[2] == name:
            return int(parts[0], 16)
    sys.exit(f"replay-dma-test: no symbol {name} in {elf}")


class Gdb:
    """Just enough of the GDB remote protocol: interrupt, write memory,
    continue."""

    def __init__(self, port: int) -> None:
        deadline = time.monotonic() + 10
        while True:
            try:
                self.sock = socket.create_connection(("127.0.0.1", port), timeout=5)
                # Small packets both ways: without this, delayed
                # acknowledgements cost tens of milliseconds per stop.
                self.sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)
                break
            except OSError:
                if time.monotonic() > deadline:
                    raise
                time.sleep(0.02)
        self.buf = b""

    def _read_packet(self) -> str:
        while True:
            m = re.search(rb"\$([^#]*)#[0-9a-fA-F]{2}", self.buf)
            if m:
                self.buf = self.buf[m.end():]
                self.sock.sendall(b"+")
                return m.group(1).decode()
            data = self.sock.recv(4096)
            if not data:
                raise EOFError
            self.buf += data

    def send(self, payload: str) -> None:
        cs = sum(payload.encode()) & 0xFF
        self.sock.sendall(f"${payload}#{cs:02x}".encode())

    def command(self, payload: str) -> str:
        self.send(payload)
        return self._read_packet()

    def stop(self) -> str:
        self.sock.sendall(b"\x03")
        while True:
            reply = self._read_packet()
            if reply[:1] in ("T", "S", "W", "X"):
                return reply

    def write(self, address: int, data: bytes) -> None:
        reply = self.command(f"M{address:x},{len(data):x}:{data.hex()}")
        if reply != "OK":
            raise RuntimeError(f"memory write refused: {reply}")


def dma_writer(port: int, buffer: int, seed: int, stats: dict) -> None:
    """Write the buffer at random moments until the program exits."""
    rng = random.Random(seed)
    seq = 0
    try:
        gdb = Gdb(port)
        gdb.send("c")  # QEMU waits for the debugger (-S)
        while True:
            time.sleep(rng.uniform(0.0005, 0.004))
            reply = gdb.stop()
            if reply[:1] in ("W", "X"):
                break
            data = b"".join(struct.pack("<I", rng.getrandbits(32)) for _ in DATA_WORDS)
            gdb.write(buffer + 4 * DATA_WORDS.start, data)
            seq += 1
            gdb.write(buffer, struct.pack("<I", seq))  # the sequence number last
            stats["writes"] = seq
            gdb.send("c")
    except (EOFError, OSError):
        pass
    except RuntimeError as err:
        stats["error"] = str(err)


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def record(elf: Path, work: Path, seed: int) -> tuple[bool, str, int]:
    port = free_port()
    stats: dict = {"writes": 0}
    qemu = subprocess.Popen(["qemu-system-arm", "-machine", "mps2-an386", "-cpu", "cortex-m4",
                             "-nographic", "-monitor", "none", "-serial", "stdio",
                             "-semihosting-config", "enable=on,target=native",
                             "-gdb", f"tcp:127.0.0.1:{port}", "-S", "-kernel", str(elf)],
                            cwd=work, stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True)
    writer = threading.Thread(target=dma_writer, args=(port, symbol(elf, "g_dma"), seed, stats),
                              daemon=True)
    writer.start()
    try:
        out, _ = qemu.communicate(timeout=300)
    except subprocess.TimeoutExpired:
        qemu.kill()
        out, _ = qemu.communicate()
        return False, "QEMU timed out\n" + out, stats["writes"]
    writer.join(timeout=10)
    if "error" in stats:
        return False, stats["error"], stats["writes"]
    return qemu.returncode == 0 and "RESULT PASS" in out, out, stats["writes"]


def chunks(data: bytes) -> list[tuple[bytes, bytes]]:
    count = struct.unpack_from("<I", data, 12)[0]
    pos, out = 16, []
    for _ in range(count):
        kind, length = data[pos:pos + 4], struct.unpack_from("<I", data, pos + 4)[0]
        out.append((kind, data[pos + 8:pos + 8 + length]))
        pos += 12 + length
    return out


def signed(version: int, parts: list[tuple[bytes, bytes]]) -> bytes:
    out = struct.pack("<4I", 0x43525342, version, 16, len(parts))
    for kind, payload in parts:
        out += kind + struct.pack("<I", len(payload)) + payload + struct.pack("<I", zlib.crc32(payload))
    return out + struct.pack("<I", zlib.crc32(out))


def dma_events(data: bytes) -> list[int]:
    """Indices of the MMIO events in a DMA buffer."""
    parts = dict(chunks(data))
    count, base, size = struct.unpack_from("<3I", parts[b"DMAR"], 0)
    assert count == 1
    mmio = parts[b"MMIO"]
    n = struct.unpack_from("<I", mmio, 0)[0]
    return [i for i in range(n) if base <= struct.unpack_from("<I", mmio, 8 + 16 * i)[0] < base + size]


def replay(backstep: str, elf: Path, rec: Path, limit: int = 400_000_000) -> subprocess.CompletedProcess:
    # A run lasts until the "DMA" has written 40 times, which takes longer
    # on a slower machine: at most POLLS polls of about 12,000
    # instructions, more than replay's default limit of 100 million.
    return subprocess.run([backstep, "replay", str(elf), str(rec), "--max-instructions", str(limit)],
                          capture_output=True, text=True, timeout=600)


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--backstep", required=True)
    ap.add_argument("--elf", required=True)
    ap.add_argument("--runs", type=int, default=10)
    args = ap.parse_args()
    backstep = str(Path(args.backstep).resolve())
    elf = Path(args.elf).resolve()
    failures = 0
    with tempfile.TemporaryDirectory() as tmp:
        recordings: list[Path] = []
        loads = dma_loads = writes = 0
        for run in range(1, args.runs + 1):
            work = Path(tmp) / f"run{run}"
            work.mkdir()
            ok, out, n_writes = record(elf, work, seed=run)
            writes += n_writes
            rec = work / "recording.bsr"
            if not ok or not rec.exists():
                failures += 1
                print(f"FAIL run {run}: the program did not finish\n{out[-2000:]}")
                continue
            r = replay(backstep, elf, rec)
            if r.returncode != 0:
                failures += 1
                print(f"FAIL run {run}: replay diverged: {(r.stderr or r.stdout).strip()[:500]}")
                continue
            m = re.search(r"(\d+) peripheral loads", r.stdout)
            loads += int(m.group(1)) if m else 0
            dma_loads += len(dma_events(rec.read_bytes()))
            recordings.append(rec)
        print(f"{'PASS' if len(recordings) == args.runs else 'FAIL'} {len(recordings)} of {args.runs} "
              f"runs with a buffer written behind the CPU's back replay exactly "
              f"({writes} DMA writes, {dma_loads} of {loads} recorded loads from the DMA buffer)")
        if not recordings:
            print("replay-dma-test: FAIL")
            return 1
        rec = recordings[0]
        data = rec.read_bytes()
        insp = subprocess.run([backstep, "inspect", str(rec)], capture_output=True, text=True)
        listed = "DMA buffer      256 bytes at" in insp.stdout and "from DMA buffers" in insp.stdout
        ok = listed and dma_loads > 0
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} backstep inspect lists the DMA buffer and its loads")

        # 3: one recorded DMA load changed, the file re-signed.
        rng = random.Random(7)
        candidates = dma_events(data)
        caught = 0
        tried = rng.sample(candidates, min(20, len(candidates)))
        for i in tried:
            parts = chunks(data)
            k = next(j for j, (kind, _) in enumerate(parts) if kind == b"MMIO")
            mmio = bytearray(parts[k][1])
            at = 8 + 16 * i + 4
            size = struct.unpack_from("<I", mmio, 8 + 16 * i + 12)[0]
            value = struct.unpack_from("<I", mmio, at)[0]
            struct.pack_into("<I", mmio, at, value ^ (1 << rng.randrange(8 * size)))
            parts[k] = (b"MMIO", bytes(mmio))
            bad = Path(tmp) / "changed.bsr"
            bad.write_bytes(signed(4, parts))
            caught += replay(backstep, elf, bad).returncode != 0
        ok = caught == len(tried) and len(tried) > 0
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} {caught} of {len(tried)} changed DMA loads (re-signed) make replay fail")

        # 4: the DMAR chunk removed (a version 3 file).
        parts = [p for p in chunks(data) if p[0] != b"DMAR"]
        bad = Path(tmp) / "no-dmar.bsr"
        bad.write_bytes(signed(3, parts))
        r = replay(backstep, elf, bad, limit=100_000_000)
        ok = r.returncode == 1
        failures += not ok
        print(f"{'PASS' if ok else 'FAIL'} without its DMA buffer list the recording does not replay "
              f"({(r.stderr or r.stdout).strip().splitlines()[0][:120] if (r.stderr or r.stdout).strip() else r.returncode})")
    print(f"replay-dma-test: {'PASS' if failures == 0 else 'FAIL'}")
    return 0 if failures == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
