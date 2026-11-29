# Quick start files

- `firmware.elf`: the overrun demo
  (`firmware/targets/qemu-mps2-an386/demo_overrun.c`), built for QEMU's
  `mps2-an386` (Cortex-M4). Its debug information names its sources
  relative to the repository: run GDB from the repository's root to see
  them.
- `crash.bsr`: a recording of it on QEMU. An interrupt handler overruns a
  16-byte buffer into `g_rx.limit`, and the main code then fails a check
  on it.

The commands are in the [README's quick start](../../README.md#quick-start-a-first-replay-in-5-minutes).
`scripts/make-quickstart.sh` makes both files again (after a change to
the demo, the recorder or the recording format), and
`scripts/quickstart-test.py` checks that they still agree with the
source.
