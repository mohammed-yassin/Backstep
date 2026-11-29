# Changelog

All notable changes to Backstep. Versions follow [Semantic
Versioning](https://semver.org/); before 1.0 the recording format and the
recorder API may still change between minor versions (a recording names
its format version, and the tools say when they cannot read it).

## [Unreleased]

### Added

- Fuzz testing (`host/crates/backstep-fuzz`): the recording parser, the
  replay engine on recordings that parse, the serial text form, mkdbg
  bundles and MCP requests. Mutants are re-signed to get past the
  checksums, and properties are checked (round trips, unchanged mkdbg
  readings, well-formed replies). It runs in CI on every commit
  ([ADR 0019](docs/adr/0019-v1-hardening.md)).
- A quick start at the top of the README: four commands, from cloning to
  `backstep why` naming the bug, on a firmware image and recording in
  `examples/quickstart/`. No board, Arm toolchain or emulator needed; CI
  checks it takes under 5 minutes.
- Signed releases: each archive and `SHA256SUMS` carries a build
  provenance attestation; check a download with `gh attestation verify`.
- A documentation site, built from the repository's Markdown by
  `scripts/docs-site.py`, which also fails CI on a broken link or anchor.
- `backstep mcp`: a Model Context Protocol server for AI agents, on stdio.
  It has 9 read-only tools: a recording's summary, its interrupt and
  fault timeline, who wrote a variable, the state at any position, stepping
  and running forwards and backwards (to a function, a source line, an
  address, or a variable's write or read), reading variables and memory,
  and FreeRTOS's tasks. It speaks MCP 2026-07-28 and the earlier
  revisions back to 2024-11-05. `step` moves by instructions or by source
  lines (like GDB's `step` and `next`), either way ([guide](docs/MCP.md),
  [ADR 0018](docs/adr/0018-mcp-server.md)).
- `backstep mkdbg show` and `backstep mkdbg attach`: mkdbg incident
  bundles. `show` reads one as mkdbg's own readers do (the probe's crash
  summary, the timeline, the triage verdicts) and checks the Backstep
  recording it names. `attach` adds a recording to a bundle or an
  incident directory, changing nothing mkdbg wrote
  ([guide](docs/MKDBG.md), [ADR 0017](docs/adr/0017-mkdbg-bundles.md)).
- `backstep mkdbg export` and `backstep mkdbg check`: `export` writes the
  crash report mkdbg's probe would write, in its layout, from a recording
  that ends in a fault (the faulting registers from the exception frame,
  checked against the replay; CFSR and its decoding; the stack and a
  backtrace), with the recording attached. `check` compares a bundle's
  crash dump with the replay of its attached recording.

- `backstep why <variable>`: the last write to a variable before the end
  of the recording (or `--at` a position): the instruction, source line,
  function and context (main code or which interrupt handler), with the
  value before and after. It also lists every earlier write, flags
  writes through the stack pointer (a stack overflow into a global), and
  finds lost updates (a race between an interrupt and the code it
  interrupted). Variables are named as in C (`g_rx.limit`, `buf[3]`),
  using the ELF's DWARF information ([guide](docs/QUERIES.md),
  [ADR 0011](docs/adr/0011-queries.md)).
- `backstep timeline`: every exception entry and return in a recording.
  For a fault, it shows the causes the core recorded and the instruction
  executed before.
- `--json` for both.
- Example bugs: `demo_stack.c` (a task stack overflow) and `demo_race.c`
  (a lost update), next to `demo_overrun.c`.
- Emulator: the Cortex-M4 floating-point unit (FPv4-SP). Every
  single-precision instruction, with all rounding modes, flush-to-zero,
  default NaN, half-precision conversions and the FPSCR exception flags
  bit for bit; CPACR access control (NOCP faults), FPCCR, FPDSCR and the
  floating-point context ([ADR 0012](docs/adr/0012-floating-point.md)).
  Exceptions with a floating-point context active push extended frames,
  with lazy state preservation (FPCCR.LSPEN, FPCAR) or at once, and
  restore them on return. CI compares 1,000,000 floating-point
  instructions with QEMU.

- Recording firmware that uses the FPU, built hard-float as STM32CubeIDE
  builds it: the snapshot holds S0-S31, FPSCR, FPCCR, FPCAR and FPDSCR at
  the start and the end; interrupts and MPU traps with a floating-point
  context replay exactly, lazy state preservation included.
- A floating-point probe for the board (`firmware/common/fp_probe.c`):
  1,600 arithmetic and conversion edge cases and 10 behaviours the
  architecture leaves open, compared with the emulator's results.
  `record_irq_hw_fp.bin` (the NUCLEO-F411RE interrupt image built
  hard-float) prints it, and `scripts/hil/m7_nucleo_f411re.py` checks it
  and the image's recordings ([hardware
  verification](docs/HARDWARE_VERIFICATION.md)). CI checks that QEMU and
  the emulator both give the expected file, and runs the image on QEMU's
  STM32F405.

- DMA buffers: `bs_record_dma_buffer(buf, size)` (with `BS_DMA_BUFFER`
  for the alignment) names a buffer a DMA controller writes. While
  recording, the CPU's accesses to it are trapped like peripheral
  accesses and its loads are logged, so replay reads what the CPU read
  ([ADR 0013](docs/adr/0013-dma-buffers.md)). Up to four buffers.
- The MPU trap emulates LDM/STM (16- and 32-bit) and LDRD/STRD, which
  code reading a DMA buffer uses (and which used to stop the core).
- `backstep inspect` lists a recording's DMA buffers and how many loads
  came from them.
- DMA tests: `scripts/replay-dma-test.py` plays a DMA controller through
  QEMU's GDB stub; `record_dma_hw.bin` and
  `scripts/hil/m7_dma_nucleo_f411re.py` use DMA2 on the NUCLEO-F411RE.

- STM32CubeIDE projects: `backstep_cube.h` (`bs_cube_record_start()`,
  `bs_cube_record_stop()`, `bs_cube_send_uart()`) configures the recorder
  from the CubeIDE linker symbols. It also routes MemManage, HardFault,
  SysTick and every device interrupt through a RAM copy of the vector
  table, so the generated handlers stay as they are. `backstep_hal.h`
  makes the HAL's `ATOMIC_` macros recordable. Six lines of setup in all
  ([guide](docs/CUBEIDE.md), [ADR 0014](docs/adr/0014-stm32-hal-and-cubeide.md)).
- `BS_IRQ_DISPATCH`: one recording stub for every interrupt, branching to
  the handler a table gives.
- `examples/stm32cubeide-nucleo-f411re`: a CubeMX-style project using the
  HAL. CI builds it with ST's HAL (`scripts/fetch-stm32cube.sh`), as
  CubeIDE does, in Debug and Release, and replays its recordings. The
  board check is `scripts/hil/m7_cube_nucleo_f411re.py`.
- `backstep import <capture>`: recordings a board sent as text
  (`BSREC BEGIN` … `BSREC END`) back into `.bsr` files, each checked.

- FreeRTOS: firmware running FreeRTOS records and replays exactly,
  recorded from inside a task ([ADR 0015](docs/adr/0015-freertos.md)).
  The interrupt stubs take the interrupted frame from the process stack
  (tasks) as well as the main stack. The kernel's port runs unchanged:
  PendSV and SVC are reproduced by replay, and the tick enters through a
  stub. A demo with four tasks, queues and an interrupt is tested on QEMU
  (`scripts/replay-rtos-test.py`, FreeRTOS from
  `scripts/fetch-freertos.sh`).

- `backstep gdb` shows FreeRTOS tasks as threads (`info threads`,
  `thread N`, `bt` in a waiting task), found from the firmware's DWARF.
  A task that is not running shows the registers it resumes with
  ([guide](docs/GDB.md#freertos-tasks-as-threads)).
- `DebugInfo::member()`: offsets of members inside a named type (from
  DWARF), for reading a kernel's structures.

- `backstep why` names the FreeRTOS task of each access (`task logger`,
  JSON `{"kind": "task", ...}`) and finds lost updates between tasks;
  example `rtos_race.c` ([guide](docs/FREERTOS.md)).
- The NUCLEO-F411RE FreeRTOS check: `record_rtos_hw.bin` and
  `scripts/hil/m8_nucleo_f411re.py`, 20 runs recorded from a task.
- The flight recorder (`backstep_flight.h`, experimental): record all the
  time in fixed RAM, keep the last stretch.
  - `bs_flight_checkpoint()` takes a packed snapshot into a ring; loads and
    interrupts go into rings of their own; the oldest segment is dropped
    when there is no room.
  - `bs_flight_stop()` ends the recording (in a fault handler too), and
    `bs_flight_write()` emits an ordinary recording.
  - The rings live in the new `.noinit_backstep` section (`BS_NOINIT`),
    so a stopped recording survives a reset. It is checked by CRCs, and
    written after the restart (`bs_flight_saved()`).
  - [ADR 0016](docs/adr/0016-flight-recorder.md).
- The flight recorder survives a reset without a stop (a watchdog, the
  reset pin): events carry the ring's lap, and after the restart
  `bs_flight_saved()` finds where they end and keeps the recording with an
  open end. Recording format version 5 marks that (no end state). Replay,
  `gdb`, `why` and `timeline` run it to the first peripheral load that was
  not recorded, or to the reset the program requested. `inspect` says so.
- `scripts/ram-budget.py`: the recorder's RAM from the linker map, against
  a budget.
- The flight recorder on the NUCLEO-F411RE: `record_irq_hw_flight.bin` and
  `scripts/hil/m9_nucleo_f411re.py`. They check a stopped recording across
  a software reset, one that the independent watchdog cut short, and the
  costs, measured with the DWT. The FreeRTOS demo runs under the flight
  recorder too (`rtos_demo_flight.elf`), and there is a guide,
  [docs/FLIGHT.md](docs/FLIGHT.md).
- Capture in ring mode: `bs_mmio_trap_enable_ring()` and
  `bs_irq_record_start_ring()`, with a callback when the ring is full;
  `bs_irq_record_dropped()`, `bs_record_dma_count()`.

### Fixed

- The overrun demo's setting (`g_rx.limit`) is 300 instead of 100. The
  overrunning byte is a letter, and 100 is `'d'`, so a small change in
  timing could make the overrun write `'d'` back over 100 and go unseen
  for thousands of interrupts. With a low byte that is not a letter, the
  first overrun always changes the setting.
- The race demo's check read its three counters with interrupts enabled.
  An interrupt between those reads looked like a lost event when none was
  lost, so the recording could end without a race in it. The counters are
  now read with interrupts masked.

- The recorder gave an interrupt whose stub was preempted at its first
  instruction several times in a row the read count of the last
  preemption instead of the first (its true interruption point). Such
  recordings are still not replayable (ADR 0009 lists the case).

### Changed

- `bs_record_end()` restores the caller's PRIMASK on return (it left
  interrupts masked).
- A trapped peripheral load costs 261 instructions instead of 255 (the
  ring mode and its lap tags share the fast path).
- Emulator: a write of AIRCR.SYSRESETREQ stops with `Stop::SystemReset`
  (it was `Stop::Unsupported`).
- The QEMU linker script has a `.noinit_backstep` (NOLOAD) section
  after `.backstep`, which start-up does not clear. A project that uses
  the flight recorder needs one too (ADR 0016).

- Recording format version 4: a `DMAR` chunk lists the DMA buffers, whose
  bytes count as zeros in the end RAM checksum. Version 3 is still read.
- The end RAM checksum takes the 1 KB below the end SP as zeros (the
  recorder's final snapshot code runs there), and its stack region starts
  at MSP when the recording ends on a task's stack.
- Recording format version 3: an `FPUS` chunk, and FPCCR in every
  interrupt event (which tells replay whether an interrupt tail-chained).
  Versions 1 and 2 are still read; a version 2 recording made with the
  FPU enabled is refused, with a message.
- The recorder's sources build with `general-regs-only` on hard-float
  GCC builds, so the capture code never touches the FPU.
- Firmware that enables the FPU must do so before recording (as
  `SystemInit` does); the test images' startup code does it for
  hard-float builds.

## [0.1.0] - 2026-11-28

The first release: record firmware on a Cortex-M4, replay it exactly on
the PC, and debug the replay with GDB, forwards and backwards.

### Recorder (C99, `recorder/`)

- Peripheral reads captured with an MPU trap (any build, no compiler
  changes), or with a Clang pass ([ADR 0003](docs/adr/0003-peripheral-read-capture.md)).
- Interrupt positions recorded by a stub per interrupt: resume PC,
  registers, peripheral-read count and a stack hash
  ([ADR 0004](docs/adr/0004-interrupt-position.md)).
- Starting-state snapshot of registers, RAM and the System Control Space
  ([ADR 0005](docs/adr/0005-starting-state.md)).
- `bs_record_begin()` / `bs_record_end()` / `bs_record_write()`: a
  recording file with checksums on every part, format version 2
  ([ADR 0008](docs/adr/0008-recording-format.md)).
- A fault while recording ends the recording (a crash dump).

### Host tools (Rust, `host/`)

- A Cortex-M4 emulator for the whole Thumb/Thumb-2 integer and DSP
  instruction set and the exception model, checked against QEMU over
  1,000,000 instructions on every change
  ([ADR 0006](docs/adr/0006-emulator.md), [ADR 0007](docs/adr/0007-exceptions.md)).
- `backstep replay`: re-runs a recording and checks every peripheral
  load, every interrupt position and the end state; any difference is
  reported, never ignored. Lookahead resolves interrupt positions that
  loop iterations share ([ADR 0009](docs/adr/0009-replaying-interrupts.md)).
- `backstep gdb`: a GDB server over the replay. Step, continue,
  breakpoints, watchpoints, and reverse-step, reverse-continue,
  reverse-next, reverse-finish ([ADR 0010](docs/adr/0010-reverse-debugging.md),
  [guide](docs/GDB.md), [VS Code](docs/VSCODE.md)).
- `backstep inspect`, `backstep crc32`, `backstep info`.

### Targets

- QEMU `mps2-an386` (Cortex-M4): the reference target for the automated
  tests.
- ST NUCLEO-F411RE: test images and bench scripts for every milestone;
  the runs on the real board are queued in
  [HARDWARE_VERIFICATION.md](docs/HARDWARE_VERIFICATION.md).

### Known limits

- No floating-point unit in the emulator yet (M7): firmware must not use
  the FPU while recording.
- Main stack only for interrupt keys; RTOS threads come in M8.
- Peripheral reads at priority -1/-2 (HardFault, NMI) and Private
  Peripheral Bus reads (SysTick, DWT) are not recorded; replay says so.
