# ADR 0017: mkdbg incident bundles

**Status:** Accepted (M10)

## Context

[mkdbg](https://github.com/JialongWang1201/mkdbg) (MIT, C; read at version
1.0.3, commit `31cb222`) does crash forensics for Cortex-M without a debug
probe:
- It keeps an *incident* in `.mkdbg/incidents/<id>/`: its metadata and a
  `bundle.json`.
- `mkdbg replay`, `mkdbg diff` and its dashboard read the bundle.

A bundle is JSON, in one of two shapes, with no version field:
- **a triage bundle** (`tools/triage_bundle.py`): `snapshot` with fault
  slices, their events, features, hypotheses and verdicts (`failure`),
  then `stage`, `dependency` and the paths of its logs;
- **a probe crash report** (the `wire` probe): `halt_signal`, `timeout`,
  `cfsr`, `cfsr_decoded`, `timestamp`, `registers` and `stack_frames`.

mkdbg's C readers (`src/replay.c`) stream the file and look for keys at
any depth:
- The crash summary takes `halt_signal`, `timeout` (integers), `pc`,
  `lr`, `sp`, `cfsr` (strings of at most 11 bytes) and `cfsr_decoded` (at
  most 255) wherever they occur, and the last one wins. A value of another
  type or a longer string makes it refuse the whole bundle.
- The timeline takes the objects of every array under a key `events`,
  with `event_id`, `age_ms` and `ts_ms` as integers and string `msg`,
  `corr_id`, `flags` and `stage`. It keeps those with a message, 128 at
  most.
- An event is a fault if its flags contain `fault` or its message
  contains `Fault`.

The probe crash report is written by `wire` (MIT, C, the same author;
read at commit `7b02a8d`), `host/wire_crash.c`:
- the keys, in this order: `halt_signal`, `halt_signal_name`,
  `registers` (r0–r12, sp, lr, pc, xpsr, each `"0x%08x"`), `cfsr`,
  `cfsr_decoded` (`"NAME — description; ..."`), `stack_frames`,
  `stack_dump_hex`, `timestamp`, `wire_version`;
- the signal is the one the fault shim passes: 11 for HardFault,
  MemManage and BusFault, 4 for UsageFault;
- 256 bytes of stack from sp, and a backtrace that takes up to 8 words
  of them with the Thumb bit set in `0x08000001..0x08FFFFFF`.

M10 asks Backstep to read and write such bundles, with round-trip tests
on mkdbg's own sample files.

## Decision

**Read a bundle as mkdbg does.** The crate `backstep-mkdbg` parses JSON
with its own small reader. That reader keeps the members' order, which
decides which key wins, and every value's byte span. Its crash summary
and timeline follow mkdbg's rules above, limits and refusals included. It
also reads a triage bundle's verdicts. `backstep mkdbg show` prints all of
this.

**Write by adding one member.** A Backstep recording goes into a bundle as
a top-level member, `backstep`:

```json
"backstep": {
  "schema": "backstep-recording/v1",
  "recording": "backstep/run-1.bsr",
  "crc32": "0x1a2b3c4d",
  "format_version": 4,
  "target": "nucleo-f411re",
  "image_crc32": "0x31752b6e",
  "peripheral_loads": 187,
  "interrupts": 126,
  "end": "state",
  "replay": "backstep replay <firmware.elf> backstep/run-1.bsr"
}
```

- `backstep mkdbg attach <bundle|incident> <recording>` copies the
  recording into `backstep/` next to the bundle. A different recording
  under the same name is refused.
- It then replaces the bundle's text with the same text plus that member,
  or with the old `backstep` member replaced. The text goes through a
  temporary file and a rename.
- Every byte mkdbg wrote stays as it was. Nothing else of the bundle is
  re-serialised: number formats, escapes and indentation are mkdbg's.
- **No key mkdbg reads.** The member avoids every key mkdbg's readers find
  at any depth:
  - `pc`, `lr`, `sp`, `cfsr`, `cfsr_decoded`, `halt_signal`, `timeout`;
  - `events`, `event_id`, `age_ms`, `ts_ms`;
  - the probe parser's `registers`, `stack_frames`, `timestamp`.
  Used there, they would overwrite mkdbg's crash summary or make it refuse
  the bundle.
- `crc32` is the recording's own checksum, its trailer. The CRC-32 of the
  whole file would be the same constant for every recording, since a
  recording ends with its checksum.
- `recording` must be a relative path that does not leave the bundle's
  directory.
- `show` checks the attached file against this description.

**Tests on mkdbg's files, without running mkdbg.**
- mkdbg's own `tests/fixtures/triage/sample_bundle.json` is in the tests,
  unchanged, with its licence and SHA-256. So is a probe crash report
  written as mkdbg's `tests/replay_test.c` writes one, padding variant
  included.
- Backstep reads each as mkdbg does: the verdict, the 3 events, the fault
  event, the crash registers.
- After attaching, and attaching again, these hold:
  - mkdbg's bytes are unchanged;
  - the crash summary and timeline are equal;
  - mkdbg's members are equal value for value;
  - there is exactly one `backstep` member.
- The tests do not build or run mkdbg. This project does not run
  third-party code in its tests, so the reference is mkdbg's readers as
  read from its source at that commit. If mkdbg changes them, this ADR and
  the readers are checked against the new commit.

**Write a crash report from a crash recording (part 2).** `backstep mkdbg
export <elf> <recording>` writes the report `wire` would write for the
recorded fault, with the recording attached:
- **Where:** the last entry to a fault handler in the recording (from the
  exception events). The replay stops at the handler's first
  instruction, where the probe would halt.
- **The frame:** LR holds EXC_RETURN. Bit 2 picks PSP or MSP, bit 4 the
  8-word frame or the 26-word one with the FP part, and xPSR bit 9 the
  alignment word. r0–r3, r12, lr, pc and xPSR are the frame's first 8
  words; r4–r11 are the core's; sp is the address above the frame.
- **Checked before written:** the faulting instruction does not complete,
  so the replay one instruction earlier holds the faulting context.
  Registers r0–r15 and xPSR (but bit 9) must equal the frame's. If not,
  `export` fails: the report would be wrong, and this is where a frame
  read wrongly (PSP, the FP part, the alignment word) shows.
- **wire's layout, byte for byte,** its decoding table, its signals and
  names, its backtrace. Three differences, each needed:
  - `generator` (`backstep 0.1.0`) takes `wire_version`'s place: it is
    not a version of `wire`.
  - `cfsr_decoded` stops at the last whole fault name within 255 bytes:
    mkdbg refuses a longer one (below).
  - The stack dump is only the bytes the recording knows. Memory above
    the stack pointer at the recording's start was never captured, and
    guessing it would make the backtrace up.
- An existing bundle is never overwritten.

**Check a crash report against its recording.** `backstep mkdbg check
<bundle> <elf>` replays the attached recording to its last fault and
compares the signal, pc, lr, sp and CFSR of mkdbg's crash summary, and
every register of a top-level `registers` object, with the replay's.
Missing values are left out; a value that is not a 32-bit hex string
differs. This is what catches a probe and a recording that disagree
about the same crash, and an edited bundle.

**Tests for part 2.**
- Unit tests: the signal per exception, the decoding and its limit, the
  string escaping, the backtrace, the exact layout.
- CLI tests on a committed crash recording: the exported bundle reads as
  mkdbg reads it; `check` agrees; a changed pc or register, or one that
  is not 32-bit hex, is reported; a recording without a fault, an
  existing bundle and a bundle without a crash dump are refused.
- `scripts/mkdbg-test.py`: 9 crashes on QEMU, from the soft-float,
  hard-float and flight recorder images (the FP frames included). Each
  report has `wire`'s keys in order and mkdbg's limits, its pc is the
  one the firmware's fault handler printed from the frame (independent
  of the replay), and `check` agrees and then reports a changed pc, lr
  and r4.
- A fault on a task's stack (PSP) is not exercised end to end yet: the
  FreeRTOS demos do not fault. The PSP choice is one bit of EXC_RETURN,
  and the self-check covers it when it runs.

**For mkdbg's maintainer.** Reading `wire` and mkdbg side by side found
three things the coordination issue would raise, besides the `backstep`
member and a version field:
1. **`wire` reads an FP frame from the wrong words.** With EXC_RETURN bit
   4 clear, `core_frame_offset` (`src/wire_regs_cm.c`) skips 18 words
   before r0. On Cortex-M the integer registers come first in the
   extended frame too (r0–r3, r12, lr, pc, xPSR, then S0–S15, FPSCR and a
   reserved word), so the offset should be 0. sp is then 26 words (plus
   alignment) above the frame, not 8. As written, a fault with an active
   FP context reports FP registers as r0–xPSR.
2. **`wire` can write a report mkdbg refuses.** `cfsr_decoded` is
   decoded into 512 bytes, but mkdbg's crash summary reads at most 255
   and refuses the bundle beyond that. A few fault bits at once are
   enough (each part is a name and a description).
3. **A UsageFault's signal has no name.** The UsageFault shim passes 4
   (SIGILL), but `signal_name` has no case for 4, so the report says
   `"UNKNOWN"`. Backstep writes the same, to stay byte for byte with
   `wire`.

## Consequences

- mkdbg users can keep a Backstep recording with an incident, and anyone
  with Backstep can check it and replay it. mkdbg itself ignores the
  member.
- A recorded crash becomes an mkdbg incident without a probe attached at
  the time, and a probe's report can be checked against a recording of
  the same crash.
- If `wire` fixes the FP frame (point 1), Backstep's output for FP faults
  already matches the fix; until then, a `wire` report of an FP fault and
  Backstep's for the same crash differ, and `check` shows where.
- **Coordination with mkdbg's maintainer.** The roadmap asks for an issue
  on mkdbg's repository: to agree on the `backstep` member and on a
  version field for bundles, and to report the three points above. That
  is a post on someone else's project, so it waits for this project's
  maintainer to open it or approve it. It is pending.
