# Roadmap

Backstep is built in 13 milestones. Each milestone is delivered through
one or more pull requests, and is only marked **Done** when every
automated acceptance test passes in CI. Acceptance tests that need a real
board are tracked separately in
[HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md) and may be completed
after the merge.

Status legend: **Done** (merged, automated criteria met) ·
**In progress** · **Planned**.

| # | Milestone | Status |
|---|-----------|--------|
| M0 | Foundation | Done (hardware check pending) |
| M1 | Prototypes for the risky parts | Done (hardware check pending) |
| M2 | Cortex-M4 emulator | Done (hardware measurement pending) |
| M3 | First recording and replay (no interrupts) | Done (hardware check pending) |
| M4 | Interrupts and faults | Done (hardware check pending) |
| M5 | GDB with step-back, v0.1 release | Done (v0.1.0; binaries published when the tag is pushed) |
| M6 | "Who wrote this?" queries | Done |
| M7 | Real-world STM32 firmware (FPU, DMA, HAL) | Done |
| M8 | FreeRTOS | Done |
| M9 | Field flight recorder | Done |
| M10 | mkdbg interoperability | Done, except the coordination issue (pending approval) |
| M11 | MCP server for AI agents | Done |
| M12 | v1.0 hardening and launch | In progress |

---

## M0: Foundation

**Goal:** a repository where every later milestone can be built and tested.

**Acceptance criteria**
- Repository layout: `recorder/` (C99), `host/` (Rust workspace),
  `firmware/`, `scripts/`, `docs/`; MIT license.
- Host tools build, lint cleanly and pass tests on Linux, macOS and
  Windows, and on the minimum supported Rust version.
- The recorder library passes host unit tests under AddressSanitizer and
  UndefinedBehaviorSanitizer.
- A QEMU self-test firmware builds with zero warnings and passes:
  startup code, UART output, SysTick interrupts, recorder CRC-32.
- The NUCLEO-F411RE blinky builds and, in QEMU's STM32F405 model, prints
  its banner and heartbeats and programs the exact RCC/GPIO register
  values the F411 needs.
- The CRC-32 is identical in C, Rust and Python's `zlib`.
- The hardware test script is itself tested against a simulated board.
- *Hardware:* blinky runs on a real NUCLEO-F411RE (LED, 115200-baud
  console, 1.000 s heartbeat timing).

## M1: Prototypes for the risky parts

**Goal:** prove or reject the three hardest ideas before building on them.

**Outcome:** peripheral-read capture is decided in
[ADR 0003](adr/0003-peripheral-read-capture.md), interrupt position in
[ADR 0004](adr/0004-interrupt-position.md) (14,035 interrupts checked
against QEMU's trace, zero errors), and the starting-state snapshot in
[ADR 0005](adr/0005-starting-state.md) (restored into a fresh machine,
identical continuation, every part shown necessary).

**Acceptance criteria**
- Peripheral-read capture: a memory-protection-unit (MPU) trap prototype
  and a compiler-instrumentation prototype both capture 100% of reads in
  a test program; the chosen approach is recorded in an ADR with its
  measured cost per access.
- Interrupt position (PC + registers + peripheral-read count + live
  stack hash) is recorded exactly and identifies the interruption point
  for at least 10,000 random interrupts in QEMU, with zero errors. Cases
  the key cannot decide are counted and handled by replay lookahead
  (ADR 0004).
- A starting-state snapshot (RAM + registers + System Control Space) can
  be captured and restored into a fresh machine with an identical
  continuation; documented in an ADR.
- *Hardware:* per-access overhead measured on NUCLEO-F411RE.

## M2: Cortex-M4 emulator

**Goal:** a Rust emulator for the ARMv7E-M Thumb/Thumb-2 integer
instruction set, exception entry and return.

**Status: done.** Part 1 (all 16-bit Thumb instructions, IT blocks, ELF
loader), part 2 (all 32-bit Thumb-2 integer and DSP instructions,
special registers, exclusives) and part 3 (exceptions: entry, return,
tail-chaining, priorities, faults, lockup, the SCB/NVIC registers) are
verified against QEMU; see [ADR 0006](adr/0006-emulator.md) and
[ADR 0007](adr/0007-exceptions.md). Floating point follows in M7.

- CI compares 1,000,000 instructions of random programs with QEMU on
  every change: the registers and xPSR before every instruction, and the
  data and stack RAM at the end of every program. The test counts
  instructions, not separate programs: each program is a random
  sequence of about 2,300 instructions with exceptions, and 460 of them
  are compared per run.
- Coverage of the decoder and exception model (`scripts/emu-coverage.sh`)
  is 93.3% of lines and 95.4% of regions, with every function executed.
- *Hardware (pending):* the STM32F411's exclusive monitor is measured by
  `scripts/hil/m2_nucleo_f411re.py`; the result sets the replay default
  for STM32F4 recordings.

**Acceptance criteria**
- 1,000,000 random instruction sequences produce identical registers,
  flags and memory to QEMU (differential testing), with zero mismatches.
- At least 90% test coverage of the instruction decoder.

## M3: First recording and replay (no interrupts)

**Status: done.**

- Part 1 adds the recording format and recorder API, the replay engine
  (`backstep replay`, `backstep inspect`), and the QEMU acceptance test
  (`scripts/replay-test.py`); see [ADR 0008](adr/0008-recording-format.md).
- Part 2 brings the same check to the NUCLEO-F411RE (`record_hw.c`): the
  board sends its recording over the UART and
  `scripts/hil/m3_nucleo_f411re.py` replays it. In CI the same image and
  script run on QEMU's netduinoplus2, and the replay must also equal
  QEMU's trace instruction for instruction
  (`scripts/qemu-nucleo-replay-smoke.py`).
- *Hardware (pending):* the run on the real board.

**Acceptance criteria**
- `backstep replay` reproduces 10 polling-only test programs instruction
  for instruction against QEMU's own execution trace.
- The self-check detects every deliberately corrupted recording.
- *Hardware:* on NUCLEO-F411RE, the replay's final registers and RAM
  checksum equal the crash dump.

## M4: Interrupts and faults

**Status: done.**

- Part 1: the recording format's version 2 adds the interrupt log (IRQS
  chunk), and replay delivers every interrupt at its recorded position
  ([ADR 0009](adr/0009-replaying-interrupts.md)). The recorder no longer
  leaves traces in the program's stack that replay cannot reproduce.
  `scripts/replay-irq-test.py` replays 100 of 100 QEMU runs exactly (about
  42,000 interrupts, 1,800 nested), plus
  10 crash recordings ended by a HardFault, and compares QEMU's trace
  with the replay's state for state, handlers included.
- Part 2 brings it to the NUCLEO-F411RE (`record_irq_hw.c`): 20 runs with
  SysTick, TIM3 and TIM4 interrupts and a run ended by a HardFault, sent
  over the UART and replayed by `scripts/hil/m4_nucleo_f411re.py`. In CI
  the same image and script run on QEMU's netduinoplus2
  (`scripts/qemu-nucleo-irq-smoke.py`).
- *Hardware (pending):* the run on the real board.

**Acceptance criteria**
- Nested interrupts from 3 sources at random rates replay exactly in
  100 of 100 QEMU runs.
- *Hardware:* 20 of 20 runs replay exactly on NUCLEO-F411RE.

## M5: GDB with step-back, v0.1 release

**Status: done** (v0.1.0).

- Part 1: replay lookahead for ambiguous interrupt keys, and interrupts
  that preempted another before its stub ran
  ([ADR 0009](adr/0009-replaying-interrupts.md)); copy-on-write emulator
  memory and watched accesses, the base for checkpoints.
- Part 2: checkpoints and reverse execution (`Timeline`), and the GDB
  server, `backstep gdb` ([ADR 0010](adr/0010-reverse-debugging.md),
  [guide](GDB.md)). `scripts/gdb-test.py` runs 30 scripted GDB sessions
  in CI, among them a reverse watchpoint that stops on the store that
  corrupted memory in `demo_overrun.c`.
- Part 3: VS Code configuration ([VSCODE.md](VSCODE.md), example
  `launch.json` and `tasks.json`), the demo GIF (made from a real
  session by `scripts/make-demo-gif.py`), and the release workflow that
  builds `backstep` for Linux, macOS (Arm and Intel) and Windows when a
  version tag is pushed. v0.1.0 is the first release.

**Acceptance criteria**
- GDB server supports continue, step, breakpoints, watchpoints,
  reverse-step, reverse-continue, reverse-next and reverse-finish.
- 30 scripted GDB sessions pass in CI; a reverse watchpoint stops on the
  exact instruction that corrupted memory.
- VS Code configuration documented; demo GIF; v0.1.0 binaries released.

## M6: "Who wrote this?" queries

**Status: done.** `backstep why <variable>` and `backstep timeline`, both
with `--json` ([guide](QUERIES.md), [ADR 0011](adr/0011-queries.md)).
`scripts/why-test.py` records three example bugs on QEMU and checks the
answers point at the lines marked in their sources:
- a buffer overrun in an interrupt handler (`demo_overrun.c`);
- a task stack overflowing into its state (`demo_stack.c`);
- a lost update between the main code and an interrupt (`demo_race.c`).

It also checks a crash's fault, its cause, and the call that led to it.

**Acceptance criteria**
- `backstep why <variable>`, interrupt/fault timeline, JSON output.
- Example bugs (stack overflow, buffer overrun, interrupt/task race) are
  each traced to the correct source line by automated tests.

## M7: Real-world STM32 firmware

**Status: done** (the board checks are queued in
[HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md)).

- Part 1: the floating-point unit in the emulator, checked against QEMU
  on 1,000,000 floating-point instructions in CI
  ([ADR 0012](adr/0012-floating-point.md)).
- Part 2: extended exception frames and lazy FP state preservation.
- Part 3: recording and replaying hard-float firmware (recording format
  version 3).
- Part 4: the NUCLEO-F411RE FPU check: a probe of 1,600 edge cases and 10
  implementation-defined behaviours that QEMU and the emulator agree on,
  and 20 hard-float recordings from the board
  (`scripts/hil/m7_nucleo_f411re.py`, pending on the board).
- Part 5: DMA buffers ([ADR 0013](adr/0013-dma-buffers.md)): the CPU's
  loads from a registered buffer are recorded, so firmware whose buffers
  a DMA controller writes replays exactly. CI plays a DMA controller
  through QEMU's GDB stub; the board check uses DMA2
  (`scripts/hil/m7_dma_nucleo_f411re.py`, pending on the board).
- Part 6: STM32 HAL and STM32CubeIDE projects
  ([ADR 0014](adr/0014-stm32-hal-and-cubeide.md), [guide](CUBEIDE.md)):
  six lines of setup. A CubeMX-style example using the HAL is built with
  ST's HAL as CubeIDE builds it (Debug and Release) and its recordings
  replay exactly on QEMU's STM32F405; the board check is
  `scripts/hil/m7_cube_nucleo_f411re.py`.

**Acceptance criteria**
- Floating-point unit: 1,000,000 differential tests against QEMU pass.
- DMA examples replay exactly; STM32 HAL and STM32CubeIDE projects work.
- Adding Backstep to a CubeIDE project takes 10 or fewer lines of setup.

## M8: FreeRTOS

**Status: done** (the board check is queued in
[HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md)). Guide:
[FREERTOS.md](FREERTOS.md).

- Part 1: FreeRTOS firmware records and replays exactly, recorded from
  inside a task ([ADR 0015](adr/0015-freertos.md)); a QEMU demo with four
  tasks, queues and an interrupt, 20 of 20 runs, traces equal QEMU's.
- Part 2: GDB threads: `info threads` lists the tasks with their
  states; a waiting task shows the registers it resumes with
  (`scripts/gdb-rtos-test.py`).
- Part 3: `backstep why` names tasks and finds a race between two tasks
  (`rtos_race.c`); the NUCLEO-F411RE image records 20 runs from a task
  (`scripts/hil/m8_nucleo_f411re.py`; 20 of 20 replay on QEMU's
  STM32F405).

**Acceptance criteria**
- A demo with 4 tasks, queues and an interrupt replays exactly
  (*hardware:* 20 of 20 runs on NUCLEO-F411RE).
- GDB `info threads` shows tasks correctly; a race-condition example is
  traced to its cause.

## M9: Field flight recorder

**Status: done** (the board check is queued in
[HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md)). Guide:
[FLIGHT.md](FLIGHT.md).

**Acceptance criteria**
- Continuous recording in a ring buffer with periodic snapshots and
  compression, within a RAM budget checked from the linker map.
- A recording survives a reset and replays correctly.
- Overhead within the targets set in M1.

**Progress**
- Part 1 ([ADR 0016](adr/0016-flight-recorder.md)): `backstep_flight.h`.
  - Checkpoints take packed snapshots into a ring, and the loads and
    interrupts go into rings of their own. The oldest segment is dropped
    when there is no room, and the recording written is an ordinary one.
  - On QEMU (`scripts/replay-flight-test.py`):
    - 40 of 40 runs replay exactly, as do crashes and recordings written
      after a reset (SYSRESETREQ). Damaged recordings are refused.
    - QEMU's trace equals the replay from a late checkpoint.
    - The recorder's RAM is checked from the linker map
      (`scripts/ram-budget.py`).
    - A trapped load costs 261 instructions (M1's 255 + 5% at most), and a
      checkpoint 8.0 instructions per byte of RAM (target 10).
- Part 2: a reset without a stop (a watchdog) is recovered as well.
  - Events carry the ring's lap, and after the restart the recorder finds
    where they end.
  - Format version 5 has an open end, and replay runs to the first
    peripheral load not recorded, or to the reset.
  - Watchdog runs on QEMU replay every recorded event up to the reset, and
    QEMU's trace equals the replay.
- Part 3: the NUCLEO-F411RE check.
  - `record_irq_hw_flight.bin` measures the costs with the DWT. It sends a
    stopped recording after a software reset, then one that the
    independent watchdog cut short (`scripts/hil/m9_nucleo_f411re.py`).
    Both replay on QEMU's STM32F405.
  - FreeRTOS works with checkpoints taken from a task: 5 of 5 recordings
    replay.
  - A guide, [FLIGHT.md](FLIGHT.md).

## M10: mkdbg interoperability

**Status: done, except the coordination issue, which is pending approval.**

**Acceptance criteria**
- Read and write mkdbg incident bundles; round-trip tests pass on mkdbg's
  own sample files.
- Coordination issue opened with the mkdbg maintainer.

**Progress**
- Part 1 ([ADR 0017](adr/0017-mkdbg-bundles.md), [guide](MKDBG.md)):
  - `backstep mkdbg show` reads a bundle as mkdbg's own readers do: the
    probe's crash summary, the timeline, the triage verdicts.
  - `backstep mkdbg attach` adds a recording as a `backstep` member and
    keeps mkdbg's bytes unchanged.
  - Round trips pass on mkdbg's own sample bundle, and on a crash report
    written as mkdbg's tests write one.
- Part 2:
  - `backstep mkdbg export` writes the crash report mkdbg's probe writes,
    in its exact layout, from a recording that ends in a fault, with the
    recording attached. The registers come from the exception frame and
    are checked against the replay before they are written.
  - `backstep mkdbg check` compares a bundle's crash dump with the replay
    of its recording, register by register.
  - 9 QEMU crashes (soft-float, hard-float, the flight recorder) export to
    reports mkdbg's readers accept, with the pc the fault handler saw;
    `check` agrees with each and reports changed dumps
    (`scripts/mkdbg-test.py`).
- The coordination issue is pending: opening it is a post on mkdbg's
  repository, for this project's maintainer to approve. ADR 0017 lists
  what it would raise.

## M11: MCP server for AI agents

**Status: done.**

**Acceptance criteria**
- Scripted MCP client tests query the timeline, ask who wrote a
  variable, and step through a recording.

**Progress**
- Part 1 ([ADR 0018](adr/0018-mcp-server.md), [guide](MCP.md)):
  - `backstep mcp` serves 9 read-only tools: summary, timeline, who
    wrote a variable, state, step, run (to a location or a variable
    access, both ways), reads, FreeRTOS tasks.
  - It speaks MCP 2026-07-28 (per-request metadata, `server/discover`)
    and 2025-11-25 to 2024-11-05 (the `initialize` handshake). Every
    tool takes an explicit position, so no state is kept for the client.
  - The scripted client test runs both eras on QEMU recordings
    (`scripts/mcp-test.py`):
    - the timeline equals `backstep timeline`'s;
    - the example bugs and the FreeRTOS race are answered as
      `backstep why` answers them;
    - 2000 steps from the start and steps at 40 random positions, both
      ways, each state equal to `backstep replay --trace`'s.
- Part 2: `step` by source line, like GDB's `step` and `next`, forwards
  and backwards. Over 1,500 line steps on a QEMU recording each stop
  where an independent implementation (the replay trace and
  `arm-none-eabi-addr2line`) says they should.

## M12: v1.0 hardening and launch

**Status: in progress.**

**Acceptance criteria**
- A new user reaches their first replay in 5 minutes or less following
  only the README.
- Fuzz testing of the recording parser; signed releases; docs site.
- A second board supported (for example nRF52840), given a volunteer
  with hardware.

**Progress**
- Part 1, fuzz testing ([ADR 0019](adr/0019-v1-hardening.md)):
  `backstep-fuzz` fuzzes the recording parser, the replay engine on
  recordings that parse, the serial text form, mkdbg bundles and MCP
  requests. Mutants are re-signed to get past the checksums, and each
  target checks a property, not only for panics. It runs in `cargo test`
  on every platform, and for 5 minutes with overflow checks in
  `scripts/ci.sh` and Linux CI.
- Part 2, the quick start ([ADR 0019](adr/0019-v1-hardening.md)): the
  README opens with four commands (clone, `cargo install`, `backstep
  replay`, `backstep why`) on a firmware image and a recording shipped in
  `examples/quickstart/`, with no board, toolchain or emulator needed.
  `scripts/quickstart-test.py` runs them as written and fails if they
  take more than 5 minutes: 76 to 83 s, building from scratch.
- Part 3, signed releases and the docs site
  ([ADR 0019](adr/0019-v1-hardening.md)):
  - Signed releases: every archive and `SHA256SUMS` gets a build
    provenance attestation (Sigstore, keyless), which users check with
    `gh attestation verify`. The release dry run signs and verifies its
    own archives.
  - The docs site: `scripts/docs-site.py` builds it from the Markdown,
    and fails on a broken link or anchor. It runs in CI.
    `.github/workflows/pages.yml` publishes it.
- Pending, for the maintainer: the first signed release (a tag), and
  turning on GitHub Pages (Settings > Pages > Source: GitHub Actions,
  and the variable `DOCS_SITE=pages`).
- Pending, for a volunteer: a second board.

