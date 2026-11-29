#!/usr/bin/env python3
"""M11 test: AI agents debug recordings through `backstep mcp`.

A scripted MCP client, as an agent's host runs one: it starts
`backstep mcp` as a subprocess and talks JSON-RPC over its stdin and
stdout, once as a 2025-11-25 client (the `initialize` handshake) and once
as a 2026-07-28 client (`server/discover`, `_meta` on every request). On
recordings made on QEMU it:

  1. Queries the timeline: the interrupt recording's events equal
     `backstep timeline --json`'s, page by page; the crash recording's
     one fault is the HardFault (INVSTATE) at the bad call target, after
     the call through the corrupted pointer (WHY-CRASH-CALL).
  2. Asks who wrote a variable: the M6 example bugs answered through MCP
     as `backstep why --json` answers them: the overrunning store in the
     IRQ8 handler (DEMO-BUG-STORE); the lost update between the main code
     and an interrupt (WHY-RACE-*). With --rtos-elf, the FreeRTOS race
     between two tasks, and the tasks themselves (list_tasks).
  3. Steps through a recording: from the start, every state that `step`
     returns equals `backstep replay --trace`'s at that position (r0-r15,
     xPSR), forwards for the first --steps instructions and then at
     random positions, stepping backwards too; `run` back from the end
     until g_rx.limit is written stops at why's last write, and `run` to
     the source line of the bug stops on it, in the handler.
  4. Steps by source line (unit line, like GDB's step, and line_over,
     like its next), forwards and backwards, from the start and from
     random positions: every stop equals the one an independent
     implementation finds from the trace and `arm-none-eabi-addr2line`.
  5. The protocol over a real pipe: an unsupported version gets the
     modern error, a legacy request before `initialize` is refused, a bad
     argument is a tool error, and the server exits when its input closes.

Usage: mcp-test.py --backstep B --firmware firmware/build/qemu-mps2-an386 [--rtos-elf rtos_race.elf]
       [--steps N]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import json
import queue
import random
import re
import subprocess
import sys
import tempfile
import threading
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
SRC = HERE.parent / "firmware/targets/qemu-mps2-an386"
MODERN = "2026-07-28"
LEGACY = "2025-11-25"

failures = 0


def check(ok: bool, name: str, detail: str = "") -> None:
    global failures
    print(f"{'PASS' if ok else 'FAIL'} {name}" + (f": {detail}" if detail and not ok else ""))
    failures += not ok


def marker(file: str, tag: str) -> int:
    lines = (SRC / file).read_text().splitlines()
    found = [i + 1 for i, l in enumerate(lines) if f"/* {tag}" in l]
    assert len(found) == 1, f"{tag} in {file}: {found}"
    return found[0]


def record(elf: Path, arg: str, work: Path, icount: str = "shift=0") -> Path:
    work.mkdir()
    semi = "enable=on,target=native" + (f",arg={arg}" if arg else "")
    subprocess.run(["timeout", "120", "qemu-system-arm", "-machine", "mps2-an386", "-cpu", "cortex-m4",
                    "-nographic", "-monitor", "none", "-serial", "null", "-semihosting-config", semi,
                    "-icount", icount, "-kernel", str(elf)], cwd=work, check=False)
    return work / "recording.bsr"


class Client:
    """An MCP client on a `backstep mcp` subprocess."""

    def __init__(self, backstep: str, modern: bool, *defaults: Path) -> None:
        self.modern = modern
        self.proc = subprocess.Popen([backstep, "mcp", *map(str, defaults)], stdin=subprocess.PIPE,
                                     stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, bufsize=1)
        self.lines: queue.Queue[str] = queue.Queue()
        threading.Thread(target=self._read, daemon=True).start()
        self.next_id = 0
        self.slowest = 0.0

    def _read(self) -> None:
        assert self.proc.stdout is not None
        for line in self.proc.stdout:
            self.lines.put(line)

    def send(self, message: dict) -> None:
        assert self.proc.stdin is not None
        self.proc.stdin.write(json.dumps(message) + "\n")
        self.proc.stdin.flush()

    def request(self, method: str, params: dict | None = None, meta: bool | None = None) -> dict:
        self.next_id += 1
        params = dict(params or {})
        if self.modern if meta is None else meta:
            params["_meta"] = {"io.modelcontextprotocol/protocolVersion": MODERN,
                               "io.modelcontextprotocol/clientInfo": {"name": "mcp-test", "version": "1"},
                               "io.modelcontextprotocol/clientCapabilities": {}}
        started = time.monotonic()
        self.send({"jsonrpc": "2.0", "id": self.next_id, "method": method, "params": params})
        reply = json.loads(self.lines.get(timeout=300))
        self.slowest = max(self.slowest, time.monotonic() - started)
        assert reply.get("id") == self.next_id, reply
        return reply

    def call(self, name: str, **args) -> dict:
        """A tool's structured result; raises on any error."""
        r = self.request("tools/call", {"name": name, "arguments": args})
        if "error" in r:
            raise RuntimeError(f"{name}: {r['error']}")
        result = r["result"]
        if result.get("isError"):
            raise RuntimeError(f"{name}: {result['content'][0]['text']}")
        text = json.loads(result["content"][0]["text"])
        assert text == result["structuredContent"], name
        return text

    def tool_error(self, name: str, **args) -> str | None:
        r = self.request("tools/call", {"name": name, "arguments": args})["result"]
        return r["content"][0]["text"] if r.get("isError") else None

    def close(self) -> int:
        assert self.proc.stdin is not None
        self.proc.stdin.close()
        try:
            return self.proc.wait(timeout=30)
        except subprocess.TimeoutExpired:
            self.proc.kill()
            return -1


def trace_states(path: Path) -> list[tuple[int, ...]]:
    """r0-r15 and xPSR before every instruction, from `replay --trace`."""
    values = [int(v, 16) for v in re.findall(r"=([0-9a-f]{8})", path.read_text())]
    return [tuple(values[i:i + 17]) for i in range(0, len(values) - 16, 17)]


class Lines:
    """Line steps computed from the trace and addr2line, independently of
    the server's DWARF reading."""

    def __init__(self, elf: Path, states: list[tuple[int, ...]]) -> None:
        pcs = sorted({st[15] & ~1 for st in states})
        out = subprocess.run(["arm-none-eabi-addr2line", "-e", str(elf)], input="\n".join(f"{a:x}" for a in pcs),
                             capture_output=True, text=True, check=True).stdout.splitlines()
        where = {}
        for a, line in zip(pcs, out):
            file, _, n = line.split(" ")[0].rpartition(":")
            where[a] = (file, int(n)) if n.isdigit() and int(n) != 0 and file != "??" else None
        self.line = [where[st[15] & ~1] for st in states]
        self.ipsr = [st[16] & 0x1FF for st in states]
        self.sp = [st[13] for st in states]

    def counts(self, q: int, p: int, over: bool) -> bool:
        return self.line[q] is not None and (not over or (self.ipsr[q] == self.ipsr[p] and self.sp[q] >= self.sp[p]))

    def forward(self, p: int, over: bool) -> int | None:
        for q in range(p + 1, len(self.line)):
            if self.counts(q, p, over) and self.line[q] != self.line[p]:
                return q
        return None

    def backward(self, p: int, over: bool) -> int | None:
        q = next((q for q in range(p - 1, -1, -1) if self.counts(q, p, over) and self.line[q] != self.line[p]), None)
        if q is None:
            return None
        first = q
        for i in range(q - 1, -1, -1):
            if self.counts(i, p, over):
                if self.line[i] != self.line[q]:
                    break
                first = i
        return first


def registers(state: dict) -> tuple[int, ...]:
    r = state["registers"]
    names = [f"r{i}" for i in range(13)] + ["sp", "lr", "pc", "xpsr"]
    return tuple(int(r[n], 16) for n in names)


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--backstep", required=True)
    ap.add_argument("--firmware", required=True)
    ap.add_argument("--rtos-elf", help="rtos_race.elf (FreeRTOS): the race between tasks, and list_tasks")
    ap.add_argument("--steps", type=int, default=2000)
    args = ap.parse_args()
    backstep = str(Path(args.backstep).resolve())
    fw = Path(args.firmware).resolve()

    def cli(*a: str) -> dict | list:
        r = subprocess.run([backstep, *a], capture_output=True, text=True, check=False)
        if r.returncode != 0:
            raise RuntimeError(r.stderr)
        return json.loads(r.stdout)

    with tempfile.TemporaryDirectory(prefix="bs-mcp-") as tmp:
        work = Path(tmp)
        irq_elf = fw / "replay_irq_test.elf"
        irq_rec = record(irq_elf, "s=5:n=40", work / "irq")
        crash_rec = record(irq_elf, "c=1:n=24", work / "crash")
        overrun_elf = fw / "demo_overrun.elf"
        overrun_rec = record(overrun_elf, "", work / "overrun")
        race_elf = fw / "demo_race.elf"
        race_rec = record(race_elf, "", work / "race")

        # ---- A 2025-11-25 client: the handshake, then calls naming files.
        legacy = Client(backstep, False)
        r = legacy.request("tools/list")
        check(r.get("error", {}).get("code") == -32600 and "initialize" in r["error"]["message"],
              "protocol: a legacy request before initialize is refused, saying what to send", json.dumps(r))
        r = legacy.request("initialize", {"protocolVersion": LEGACY, "capabilities": {},
                                          "clientInfo": {"name": "mcp-test", "version": "1"}})
        info = r["result"]
        check(info["protocolVersion"] == LEGACY and info["serverInfo"]["name"] == "backstep"
              and "tools" in info["capabilities"], f"protocol: initialize agrees on {LEGACY}", json.dumps(info))
        legacy.send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        tools = legacy.request("tools/list")["result"]["tools"]
        check({t["name"] for t in tools} >= {"list_events", "why_variable", "step", "run", "get_state"}
              and all(t["annotations"]["readOnlyHint"] for t in tools),
              f"protocol: tools/list has the {len(tools)} tools, all read-only", json.dumps([t["name"] for t in tools]))

        # 1. The timeline, page by page, equals the CLI's.
        files = {"elf": str(irq_elf), "recording": str(irq_rec)}
        got, offset = [], 0
        while offset is not None:
            page = legacy.call("list_events", offset=offset, limit=200, **files)
            got += page["events"]
            offset = page["next_offset"]
        want = cli("timeline", str(irq_elf), str(irq_rec), "--json")
        check(got == want and len(want) > 100,
              f"timeline: list_events (in pages of 200) equals backstep timeline --json ({len(want)} events)",
              f"{len(got)} vs {len(want)}")
        faults = legacy.call("list_events", kind="faults", elf=str(irq_elf), recording=str(crash_rec))
        call_line = marker("replay_irq_test.c", "WHY-CRASH-CALL")
        f = faults["events"][0] if faults["events"] else {}
        check(faults["total"] == 1 and f.get("name") == "HardFault" and f.get("causes") == ["invstate"]
              and f["at"]["address"] == 0x1000 and f["previous"]["line"] == call_line,
              f"timeline: the crash's one fault is the HardFault (INVSTATE) at 0x1000, after the call at "
              f"line {call_line}", json.dumps(faults))
        at_fault = legacy.call("get_state", position=f.get("position", 0) + 1, elf=str(irq_elf),
                               recording=str(crash_rec))
        check(at_fault["context"] == {"kind": "handler", "exception": 3, "name": "HardFault"}
              and int(at_fault["registers"]["cfsr"], 16) & (1 << 17),
              "timeline: one instruction into the fault, the HardFault handler runs with CFSR.INVSTATE set",
              json.dumps(at_fault["context"]))

        # 2. Who wrote a variable: the example bugs, as the CLI answers.
        def same_as_cli(client: Client, elf: Path, rec: Path, var: str) -> dict:
            w = client.call("why_variable", variable=var, max_writes=1_000_000, elf=str(elf), recording=str(rec))
            w.pop("writes_total")
            return w if w == cli("why", str(elf), str(rec), var, "--json") else {}

        w = same_as_cli(legacy, overrun_elf, overrun_rec, "g_rx.limit")
        bug = marker("demo_overrun.c", "DEMO-BUG-STORE")
        last = (w or {}).get("last_write") or {}
        check(last.get("at", {}).get("line") == bug and last["at"]["function"] == "rx_isr"
              and last["context"] == {"kind": "handler", "exception": 24, "name": "IRQ8"},
              f"why: g_rx.limit was last written by the overrunning store (line {bug}) in the IRQ8 handler, "
              "as backstep why says", json.dumps(last))
        w = same_as_cli(legacy, race_elf, race_rec, "g_events")
        lines = {t: marker("demo_race.c", t) for t in ("WHY-RACE-READ", "WHY-RACE-ISR", "WHY-RACE-STORE")}
        lost = (w or {}).get("lost_updates") or [{}]
        l = lost[-1]
        check(l.get("read", {}).get("at", {}).get("line") == lines["WHY-RACE-READ"]
              and all(x["at"]["line"] == lines["WHY-RACE-ISR"] for x in l["lost"])
              and l["write"]["at"]["line"] == lines["WHY-RACE-STORE"],
              f"why: the lost update on g_events (read line {lines['WHY-RACE-READ']}, the handler's write "
              f"line {lines['WHY-RACE-ISR']}, overwritten at line {lines['WHY-RACE-STORE']}), as backstep why says",
              json.dumps(l)[:400])
        check(legacy.slowest < 60, f"latency: the slowest call took {legacy.slowest:.1f} s")
        bad = legacy.tool_error("why_variable", variable="g_no_such", elf=str(overrun_elf), recording=str(overrun_rec))
        check(bad is not None and "g_no_such" in bad, "protocol: an unknown variable is a tool error the agent "
              "can read", str(bad))
        check(legacy.close() == 0, "protocol: the server exits (status 0) when its input closes")

        # ---- A 2026-07-28 client: no handshake, _meta on every request,
        # the recording given once on the command line.
        modern = Client(backstep, True, overrun_elf, overrun_rec)
        d = modern.request("server/discover")["result"]
        check(d["resultType"] == "complete" and MODERN in d["supportedVersions"]
              and d["_meta"]["io.modelcontextprotocol/serverInfo"]["name"] == "backstep",
              f"protocol: server/discover lists {MODERN}", json.dumps(d)[:300])
        modern.next_id += 1
        modern.send({"jsonrpc": "2.0", "id": modern.next_id, "method": "tools/list",
                     "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "1900-01-01",
                                          "io.modelcontextprotocol/clientCapabilities": {}}}})
        r = json.loads(modern.lines.get(timeout=60))
        check(r.get("error", {}).get("code") == -32022 and MODERN in r["error"]["data"]["supported"],
              "protocol: an unsupported version gets UnsupportedProtocolVersionError listing the supported",
              json.dumps(r))

        # 3. Stepping through the overrun recording: every state equals the
        # trace, and the bug is found by running backwards.
        summary = modern.call("recording_summary")
        end = summary["end"]
        trace = work / "overrun.trace"
        subprocess.run([backstep, "replay", str(overrun_elf), str(overrun_rec), "--trace", str(trace)],
                       capture_output=True, check=True)
        states = trace_states(trace)
        check(len(states) == end + 1, f"step: the trace has a state for each of the {end + 1} positions",
              f"{len(states)}")
        position, bad = 0, []
        for _ in range(min(args.steps, end)):
            s = modern.call("step", position=position)
            position = s["position"]
            if registers(s["state"]) != states[position]:
                bad.append(position)
        check(not bad and position == min(args.steps, end),
              f"step: {position} single steps from the start, each state equal to the trace's", f"first {bad[:5]}")
        rng = random.Random(11)
        bad = []
        for p in rng.sample(range(end + 1), 40):
            n = rng.randint(1, 5000)
            back = modern.call("step", position=p, count=n, direction="backward")
            fwd = modern.call("step", position=p, count=n)
            for s in (back, fwd, modern.call("get_state", position=p)):
                if registers(s.get("state", s)) != states[s["position"]]:
                    bad.append(s["position"])
        check(not bad, "step: 40 random positions, stepping up to 5000 instructions each way, every state "
              "equal to the trace's", f"{bad[:5]}")
        why = modern.call("why_variable", variable="g_rx.limit")
        back = modern.call("run", position=end, direction="backward", until_variable="g_rx.limit")
        check(back["stopped"] == "variable" and back["position"] == why["last_write"]["position"]
              and back["access"]["at"]["line"] == bug and back["access"]["after"] == why["value"],
              f"run: backwards from the end until g_rx.limit is written stops at the overrunning store "
              f"(position {why['last_write']['position']}, line {bug})", json.dumps(back.get("access")))
        to_line = modern.call("run", position=0, until_location=f"demo_overrun.c:{bug}")
        check(to_line["stopped"] == "location" and to_line["state"]["location"]["line"] == bug
              and to_line["state"]["context"]["name"] == "IRQ8",
              f"run: forwards to demo_overrun.c:{bug} stops on the line, in the IRQ8 handler",
              json.dumps(to_line["state"]["location"]))
        limit = int(re.search(r"#define LIMIT (\d+)u", (SRC / "demo_overrun.c").read_text()).group(1))
        before = modern.call("read_variable", variable="g_rx.limit", position=back["position"])
        after = modern.call("read_variable", variable="g_rx.limit", position=back["position"] + 1)
        check(before["value"] == limit and after["value"] == why["value"] != limit,
              f"read_variable: g_rx.limit is {limit} before the store and {why['value']} after it")
        # 4. Line steps, against the independent implementation.
        lines = Lines(overrun_elf, states)
        rng = random.Random(7)
        for unit, over in (("line", False), ("line_over", True)):
            bad, n = [], 0
            starts = [0] + rng.sample(range(end + 1), 15)
            for start in starts:
                for direction in ("forward", "backward"):
                    p = start
                    for _ in range(25):
                        want = (lines.forward if direction == "forward" else lines.backward)(p, over)
                        s = modern.call("step", position=p, unit=unit, direction=direction)
                        n += 1
                        got = s["position"] if s["stopped"] == "count" else None
                        if got != want:
                            bad.append((unit, direction, p, got, want, s["stopped"]))
                        if got is None:
                            break
                        loc = s["state"]["location"]
                        if Path(loc["file"] or "").name != Path(lines.line[got][0]).name or loc["line"] != lines.line[got][1]:
                            bad.append((unit, direction, p, "location", loc, lines.line[got]))
                        p = got
            check(not bad and n > 400, f"step: {n} {unit} steps forwards and backwards from 16 positions, each "
                  "stop the one found independently from the trace and addr2line", f"{bad[:4]}")
        counted = modern.call("step", position=0, unit="line", count=10)
        one_by_one = 0
        for _ in range(10):
            one_by_one = modern.call("step", position=one_by_one, unit="line")["position"]
        check(counted["position"] == one_by_one, "step: 10 lines at once stop where 10 single line steps do")
        err = modern.tool_error("step", position=end + 1)
        check(err is not None and "past the end" in err, "protocol: a position past the end is a tool error", str(err))
        check(modern.close() == 0, "protocol: the server exits (status 0) when its input closes")

        # FreeRTOS: a race between two tasks, and the tasks.
        if args.rtos_elf:
            elf = Path(args.rtos_elf).resolve()
            rec = record(elf, "", work / "rtos_race", icount="shift=0,sleep=off")
            rtos = Client(backstep, True, elf, rec)
            w = rtos.call("why_variable", variable="g_events", max_writes=1_000_000)
            w.pop("writes_total")
            cli_w = cli("why", str(elf), str(rec), "g_events", "--json")
            lost = w["lost_updates"]
            check(w == cli_w and lost and lost[0]["read"]["context"]["kind"] == "task",
                  "rtos: the lost update between two tasks, named by task, as backstep why says")
            tasks = rtos.call("list_tasks")["tasks"]
            names = {t["name"] for t in tasks}
            check({"counter A", "counter B"} <= names and sum(t["current"] for t in tasks) == 1,
                  f"rtos: list_tasks names the tasks ({sorted(names)}), one running", json.dumps(tasks))
            state = rtos.call("get_state", position=lost[0]["read"]["position"])
            check(state["context"] == lost[0]["read"]["context"],
                  "rtos: get_state at the stale read names the task that made it", json.dumps(state["context"]))
            rtos.close()

    print(f"mcp-test: {'PASS' if failures == 0 else 'FAIL'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
