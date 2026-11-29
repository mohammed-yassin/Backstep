#!/usr/bin/env python3
"""M12 test: a first replay within 5 minutes, following only the README.

1. Runs the README's quick start block (between the `quickstart`
   markers) as written, with a fresh build directory and install root.
   The one change: instead of cloning from GitHub, the clone's directory
   gets this repository's committed files at HEAD (as `git archive`
   gives them, which works in CI's shallow checkouts too). Times it.
2. Checks what it printed: the replay passes, and `why` names the
   overrunning store (DEMO-BUG-STORE in demo_overrun.c) in the IRQ8
   handler.
3. Checks the committed files still agree with the source:
   examples/quickstart/firmware.elf has no build directory in its debug
   information, and the demo built and recorded now gives the same
   answer.

Usage: quickstart-test.py [--limit SECONDS] [--rerecord]

SPDX-License-Identifier: MIT
"""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "firmware/targets/qemu-mps2-an386/demo_overrun.c"

failures = 0


def check(ok: bool, name: str, detail: str = "") -> None:
    global failures
    print(f"{'PASS' if ok else 'FAIL'} {name}" + (f": {detail}" if detail and not ok else ""))
    failures += not ok


def quickstart_block() -> list[str]:
    text = (ROOT / "README.md").read_text()
    m = re.search(r"<!-- quickstart[^>]*-->\s*```bash\n(.*?)```\s*<!-- /quickstart -->", text, re.DOTALL)
    assert m, "no quickstart block in README.md"
    return [l for l in m.group(1).splitlines() if l.strip()]


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--limit", type=int, default=300)
    ap.add_argument("--rerecord", action="store_true",
                    help="also build the demo and record it on QEMU (needs the Arm toolchain and QEMU)")
    args = ap.parse_args()
    bug = next(i + 1 for i, l in enumerate(SRC.read_text().splitlines()) if "/* DEMO-BUG-STORE" in l)

    commands = quickstart_block()
    clone = re.match(r"git clone (\S+) && cd (\S+)$", commands[0])
    check(clone is not None and clone.group(1).startswith("https://github.com/") and len(commands) == 4,
          "README: the quick start is a clone, an install and two commands", "\n".join(commands))
    if clone is None:
        return 1
    d = clone.group(2)
    script = "\n".join([f"mkdir {d} && git -C {ROOT} archive HEAD | tar -x -C {d} && cd {d}", *commands[1:]])

    with tempfile.TemporaryDirectory(prefix="bs-quickstart-") as tmp:
        work = Path(tmp)
        env = dict(os.environ, CARGO_TARGET_DIR=str(work / "target"), CARGO_INSTALL_ROOT=str(work / "cargo"),
                   PATH=f"{work / 'cargo/bin'}{os.pathsep}{os.environ['PATH']}")
        started = time.monotonic()
        r = subprocess.run(["bash", "-euo", "pipefail", "-c", script], cwd=work, env=env,
                           capture_output=True, text=True, check=False)
        took = time.monotonic() - started
        out = r.stdout
        check(r.returncode == 0, "README: the quick start's commands all succeed", (r.stdout + r.stderr)[-1500:])
        check(took <= args.limit, f"README: from clone to answer in {took:.0f} s (at most {args.limit} s), "
              "building backstep from scratch", "")
        check("replay: PASS" in out, "README: the recording replays", out[-500:])
        check(f"rx_isr at demo_overrun.c:{bug}" in out and "write by IRQ8 handler" in out,
              f"README: why names the overrunning store (demo_overrun.c:{bug}) in the IRQ8 handler", out[-500:])
        readme = (ROOT / "README.md").read_text()
        shown = [l for l in out.splitlines() if l.startswith(("g_rx.limit", "last written", "  position", "     "))][:5]
        check(all(l in readme for l in shown) and len(shown) == 5,
              "README: the output it shows is the output the commands print", "\n".join(shown))

        elf = ROOT / "examples/quickstart/firmware.elf"
        data = elf.read_bytes()
        check(b"/home/" not in data and str(ROOT).encode() not in data,
              "files: the committed ELF names no build directory")
        if args.rerecord:
            subprocess.run(["make", "-s", "-C", str(ROOT / "firmware"), "quickstart"], check=True,
                           capture_output=True)
            fresh = ROOT / "firmware/build/quickstart/demo_overrun.elf"
            rec_dir = work / "rec"
            rec_dir.mkdir()
            subprocess.run(["timeout", "120", "qemu-system-arm", "-machine", "mps2-an386", "-cpu", "cortex-m4",
                            "-nographic", "-monitor", "none", "-serial", "null", "-semihosting-config",
                            "enable=on,target=native", "-icount", "shift=0", "-kernel", str(fresh)],
                           cwd=rec_dir, check=False)
            backstep = work / "cargo/bin/backstep"
            r = subprocess.run([str(backstep), "why", str(fresh), str(rec_dir / "recording.bsr"), "g_rx.limit"],
                               capture_output=True, text=True, check=False)
            check(f"rx_isr at demo_overrun.c:{bug}" in r.stdout,
                  "files: the demo built and recorded now gives the same answer as the committed files",
                  r.stdout + r.stderr)

    print(f"quickstart-test: {'PASS' if failures == 0 else 'FAIL'}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
