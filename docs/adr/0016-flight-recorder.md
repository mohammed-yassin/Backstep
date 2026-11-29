# ADR 0016: The flight recorder

**Status:** Accepted (M9)

## Context

Up to M8 a recording is one stretch between `bs_record_begin()` and
`bs_record_end()`. Its snapshot is taken at the start, and its logs grow
until the end. When a log is full, the recording is unusable. That fits a
debugging session, but not a device in the field, where nobody knows when
the fault will come. M9 records all the time in a fixed amount of RAM and
keeps the last stretch that fits, so that a fault, an assertion or a reset
can still be replayed afterwards. The acceptance criteria are:

- a ring buffer with periodic snapshots and compression, within a RAM
  budget checked from the linker map;
- a recording that survives a reset and replays correctly;
- overhead within the targets set in M1.

## Decision

**Segments.**
- `bs_flight_checkpoint()`, called by the program (from its main loop or a
  task), takes a snapshot.
- A snapshot and the events recorded after it form a segment.
- Peripheral loads and interrupts go into two rings, each a power-of-two
  array of the same events as before, indexed by the running counter
  modulo the size.
- Snapshots go into a third ring, the store. The recorder keeps up to 16
  segments.
- When a ring has no room left, the oldest segment is dropped. The newest
  segment is never dropped: if it fills a ring on its own, its events are
  lost. That counts as an overflow, and the history restarts at the next
  checkpoint.
- `bs_flight_stop()` ends the recording exactly as `bs_record_end()` does.
- `bs_flight_write()` emits the oldest kept snapshot and every event
  since, as an ordinary version-4 recording (ADR 0008). Each interrupt's
  read count is rebased to that snapshot. `backstep replay`, the debugger
  and the queries need no change.

**Capture in ring mode.**
- The MPU-trap handler and the interrupt recorder store event *n* at
  `ring[n & mask]` while a room counter is not zero.
- A plain log is the same code with an all-ones mask and its capacity as
  room, so the fast path is shared.
- When room runs out, a callback (the flight recorder's) drops the oldest
  segment and returns the new room. This happens in the capture handler
  or an interrupt stub, which cannot preempt each other there.
- The look-back for interrupts that preempted a stub's entry (ADR 0009)
  stops at the newest segment's first event (the floor).
- The callbacks are on the stubs' small scratch stacks, so they use macros
  and leaf calls. `scripts/check-stack-usage.py` adds the calls made
  through function pointers to the call graph by hand.

**Snapshots are packed.**
- A packed snapshot is the snapshot header, the floating-point state, then
  the static RAM and the whole stack area, as 32-bit words coded in
  one-word tokens: *n* zeros, *n* literals, or *n* copies of one word.
- RAM is mostly zeros (`.bss`, free heap, dead stack) or fill patterns
  (stack painting), which this codes in a token or two, at a few
  instructions per word. LZ-style coding was rejected: it compresses
  better, but a checkpoint runs with interrupts masked, and a search
  window costs time and RAM there.
- Packing writes straight into the store. Before each new word, a room
  check drops the oldest segment if its snapshot starts there.
- If a snapshot does not fit even after dropping every older segment, it
  fails, and the history goes on from the newest segment.
- No CRC is computed at the checkpoint: the snapshot's RAM CRC is computed
  from the packed copy when the recording is written.

**Replay passes checkpoints exactly.** A checkpoint inside the replayed
stretch must leave the same state as on the chip, where it took a
snapshot, although replay does not take one. The recorder's flag
`s_running` is in `.backstep`, which replay does not have, so it reads as
0 there, and the checkpoint's C part returns at once.

The checkpoint's naked wrapper runs in both, and around that C part it:
1. masks interrupts;
2. executes one floating-point instruction if the FPU is accessible, as
   the snapshot code would. This may create a new floating-point context
   (CONTROL.FPCA, FPSCR from FPDSCR), which must happen in replay too
   (ADR 0012);
3. zeroes the 1280 bytes below its stack (`BS_FLIGHT_SCRATCH_BYTES`) that
   the snapshot code may use;
4. zeroes r0-r3 and r12;
5. only then restores PRIMASK: an interrupt pending since the mask is taken
   there, and its key (ADR 0004) must not see registers that differ
   between the two paths.

A replay that starts at a checkpoint resumes in the wrapper after the C
part, which reads no recorder state from there on. Checkpoints from an
interrupt handler do nothing, on the chip too.

**Surviving a reset.**
- The rings, the store and the flight recorder's state are in a new
  section, `.noinit_backstep` (`BS_NOINIT`). It is NOLOAD, and the startup
  code does not clear it, so a reset (not a power cycle) keeps it.
- Whether recording is running is in `.backstep`, which is cleared, so
  nothing records after a restart until `bs_flight_start()`.
- `bs_flight_stop()` stores CRCs of:
  - the oldest packed snapshot;
  - the recording's events;
  - the recorder's state, which holds the image's CRC.
- `bs_flight_saved()` checks the state CRC and the image's CRC (the same
  firmware), and `bs_flight_write()` checks the rest before it writes
  anything. A damaged recording is refused, not written.

**A reset without a stop (part 2).** A watchdog, the reset pin or a reset
from software ends the recording without `bs_flight_stop()`: no end state
is captured. The loads and interrupts recorded up to the reset are in the
rings, but the counters that say how many are in `.backstep`, which
start-up clears. So each event carries its *lap*, the ring's turn it was
written in:
- `n >> log2(ring size)`, in the spare bytes of a load event (24 bits,
  stored with the size in one word, after the rest of the event) and in
  bits 23-16 of an interrupt event's exception number (written last);
- `bs_flight_start()` fills the rings with ones, which match no lap.
- After a restart, `bs_flight_saved()` finds the recording still marked
  running. It checks the static part of the state (its own CRC from the
  start) and the segment table.
- It then walks each ring from the oldest segment's first event while the
  laps are right. A slot that still holds the previous turn's event, or
  the fill, ends the walk, and so does an event that a reset cut short.
- The segment table's first and count are one word, so a reset in the
  middle of an eviction leaves it whole.
- Packing a snapshot overwrites only store words whose segment was
  already dropped.
- The recording is then sealed as after a stop, but with an open end, and
  written as format version 5 (ADR 0008).

Replay of an open end checks no end state. It runs until it has used every
recorded load and interrupt and the program either needs a peripheral load
that was not recorded, asks for a system reset (the emulator now stops
there with `Stop::SystemReset`), or runs a million instructions without a
load. That position is the end of the timeline, for `backstep gdb`, `why`
and `timeline` too. The lap tags cost no time: the trap now finds its ring
and counters from one address, and a trapped load costs 261 instructions
(262 in part 1).

**RAM budget.**
- `scripts/ram-budget.py` reads the sizes of `.backstep` and
  `.noinit_backstep` from the linker map. It lists the largest objects in
  them (from the ELF) and fails when their sum exceeds the budget.
- In the QEMU test image the rings and the store are 39 KB:
  - 1024 loads: 16 KB;
  - 128 interrupts: 10.5 KB;
  - a 12 KB store.
- The rest of the recorder is about 2 KB.
- `--gc-sections` now drops the M3 recorder's state from flight-only
  images: a file's `.backstep` input section goes as one piece, so the DMA
  table and the debugger's resume header moved to sections of their own
  (`BS_STATE_IN`).

**Overhead targets.** M1 measured the cost of a trapped load
(ADR 0003: 247 instructions on QEMU, 255 after M7's multi-word loads),
without setting a number to stay under. M9 sets two targets:
- a trapped load, plain log or ring, costs at most M1's 255 + 5%;
- a checkpoint costs at most 10 instructions per byte of RAM snapshotted.

**On the NUCLEO-F411RE (part 3).** `record_irq_hw_flight.bin` runs the M4
interrupt work under the flight recorder and crosses two resets, its
phase kept in `BS_NOINIT` memory:
1. The DWT cycle counter measures a trapped load (plain log and ring) and
   a checkpoint, in a recording that is discarded, because DWT reads
   cannot be replayed.
2. A stretch ends with `bs_flight_stop()`, then a reset from software.
3. After the restart that recording is sent. A second stretch starts the
   independent watchdog and never feeds it.
4. After the watchdog reset, the open-ended recording is sent with RCC_CSR,
   which names the reset's cause.

What the handlers read to decide anything stays in `.bss`, which the
snapshots hold. On QEMU, which models no IWDG, the image resets itself
after a second. **FreeRTOS** needs nothing new: the M8 demo's monitor
task takes the checkpoints on its own stack (PSP), and the heap, with
every task's stack in it, packs from 57.7 KB into about 2.2 KB.

## Results

`scripts/replay-flight-test.py`, on QEMU:

| Check | Result |
|-------|--------|
| Runs of the M4 workload under the flight recorder, 20 seeds, soft- and hard-float | 40 of 40 replay exactly; every history wrapped (segments evicted) |
| Crash runs, the stop in the fault handler | 5 of 5 replay to the crash |
| Resets after the stop: written after the restart | 5 of 5 replay exactly |
| Watchdog runs: a timer handler resets the core mid-run, no stop (part 2) | 5 of 5, and 1 of 1 before the rings first wrap, recovered as open ends; each replays every recorded event, up to the reset the program requested |
| Damaged events, damaged store after the reset; an overflowed segment | all refused, nothing written |
| QEMU's trace vs the replay, state for state, from a late checkpoint (4 runs: soft float, hard float, crash, watchdog) | identical, 0.36 to 0.75 million states each, checkpoints and interrupts included |
| Open ends cut from a QEMU recording at 3 points (`tests/timeline.rs`) | each replays the full recording's states up to the first load not recorded |
| FreeRTOS demo, checkpoints from a task (part 3) | 5 of 5 recordings replay exactly |
| The NUCLEO-F411RE image on QEMU's STM32F405 (part 3) | the stopped recording (after a software reset) and the open-ended one (after the image's reset in place of the watchdog) both replay; recorder RAM 38,096 bytes, budget 40,960 |
| A trapped load (mmio_trap_test) | 261 instructions, plain log and ring (target 267) |
| A checkpoint, 8.6 KB of RAM (packed into 748 bytes) | 8.1 instructions per byte (target 10): about 70 k instructions with interrupts masked |
| Recorder RAM, from the linker map | 41,148 bytes, budget 45,056 |

## Consequences

- Interrupts are masked during a checkpoint for about 8 instructions per
  byte of RAM snapshotted: about 0.7 ms for 8.6 KB at 100 MHz. The program
  chooses where and how often checkpoints run. A later version may pack
  only the RAM that changed.
- The history is between one and sixteen segments long: the newest
  segment must fit in the rings on its own. A segment that does not fit
  is lost, and it is counted.
- A reset without `bs_flight_stop()` gives a recording with no end state:
  replay shows how execution got to the reset, but no final RAM checksum
  confirms it. Stopping from a handler where one runs before the reset (a
  window watchdog's early warning, a fault) gives the full check.
- Instructions after the last recorded event that make no peripheral load
  (a hang in a loop on RAM) replay up to a million instructions.
- DMA buffers are refused for now (the snapshot would read them while
  they trap).
- The program must not read the recorder's state while recording: in
  replay it reads as zero.
- Existing linker scripts need a `.noinit_backstep` (NOLOAD) section;
  without one the linker places the section where it likes, and it may be
  cleared at start-up.
