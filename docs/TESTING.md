# Testing

Backstep's value depends on replay being *exact*, so testing is part of
the design, not an afterthought. This document explains what is tested,
how, and how to run it.

## Rules

1. Every change comes with tests, including failure cases.
2. A pull request is merged only when `scripts/ci.sh` passes locally **and**
   GitHub Actions CI is green.
3. Warnings are errors everywhere: C (`-Wall -Wextra -Werror` plus extra
   flags), Rust (`clippy -D warnings`, docs with `-D warnings`).
4. Tests must be able to fail. New checks are tried against a broken input
   at least once to confirm they catch it (mutation testing: introduce a
   bug on purpose, confirm the suite reports it).
5. Behaviour that only real hardware can confirm is listed in
   [HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md) with a script to
   check it.

## Test layers

| Layer | What it proves | Where |
|-------|----------------|-------|
| Rust unit and integration tests | Host logic and the CLI behave as specified | `host/crates/*/src`, `host/crates/*/tests` |
| Recorder unit tests (ASan + UBSan) | Recorder logic is correct and memory-safe | `recorder/tests/` |
| Cross-language checks | C, Rust and Python `zlib` compute identical CRC-32 values | `recorder/tests/`, `crc32.rs`, `scripts/ci.sh` |
| QEMU self-tests | Firmware startup, interrupts and recorder code run correctly on a Cortex-M4 | `firmware/targets/qemu-mps2-an386/`, `scripts/qemu-run.sh` |
| QEMU board smoke tests | Nucleo firmware programs the right registers, and the Nucleo trap and exclusive-monitor tests run end to end, before reaching hardware | `scripts/qemu-nucleo-smoke.sh`, `scripts/qemu-nucleo-trap-smoke.sh`, `scripts/qemu-nucleo-excl-smoke.sh` |
| Decoder vectors | The load/store decoder agrees with the GNU assembler on 1,131 encodings (LDM/STM and LDRD/STRD included); 2 M random encodings decode consistently | `recorder/tests/test_thumb_ldst.c`, `gen_ldst_vectors.py` |
| MPU trap tests (QEMU) | Every load/store form, IT blocks, LDM/STM and LDRD/STRD on a trapped RAM window (one log entry per word inside it), interrupts at both priorities, genuine-fault detection | `firmware/targets/qemu-mps2-an386/mmio_trap_test.c` |
| Capture comparison | MPU trap and Clang pass capture byte-identical logs of the same workload | `scripts/capture-compare.sh` |
| Interrupt positions | 14,000 recorded interrupt contexts match QEMU's per-instruction trace; the key is unique or provably safe | `scripts/irq-position-test.sh`, `scripts/irq-position-check.py` |
| Snapshot restore | A snapshot restored into a fresh QEMU continues identically; leaving out any part changes the result | `scripts/snapshot-restore-test.sh`, `scripts/snapshot_tool.py` |
| Interrupt recorder logic | Context fields, alignment padding, stack hash, preemption before the stub's first instruction, counting without a log and after stop | `recorder/tests/test_irq_record.c` |
| Emulator differential test | 1,000,000 instructions of random Thumb and Thumb-2 programs with exceptions: every register and xPSR (flags, Q, GE, IT, IPSR) identical to QEMU before every instruction, data and stack RAM identical at the end; all 287 instruction classes and 22 kinds of exception event (including lockup) happen | `scripts/emu-difftest.py` |
| Floating-point differential test (M7) | 1,000,000 floating-point instructions (FPv4-SP) in random programs that also run integer code and take exceptions: S0-S31 and FPSCR identical to QEMU before every instruction, with every core register, and RAM at the end; operands biased to edge values (NaNs, infinities, denormals, limits); all 75 floating-point instruction classes (arithmetic, conversions, compares, transfers, loads and stores, in IT blocks), NOCP, UNDEFINED and alignment faults, each of the six exception flags, each rounding mode, FZ, DN and AHP; handlers use the FPU too, so exceptions push extended frames (lazily or at once), preserve state lazily, and restore it or return lazily | `scripts/emu-difftest.py --fpu` |
| Replay (M3) | 10 polling programs recorded on QEMU replay with every peripheral load and the end state matching; QEMU's own trace of each equals the replay's instruction for instruction; byte flips and truncation rejected by the checksums, 42 re-signed corruptions caught by replay | `scripts/replay-test.py` |
| Replay with interrupts (M4) | 100 QEMU runs with nested interrupts from 3 sources at random rates replay exactly (every load, every interrupt at its recorded position, end registers and RAM); 10 crash recordings ended by a HardFault replay; 20 recordings whose interrupt keys are ambiguous replay by lookahead; QEMU's trace equals the replay's state for state, handlers included, also for an ambiguous one; IRQS byte flips rejected, 19 re-signed IRQS edits caught | `scripts/replay-irq-test.py` |
| Replay with the FPU (M7) | A hard-float image (built as STM32CubeIDE does) whose main code and two of three interrupt handlers use the FPU: 40 QEMU runs replay exactly, with lazy preservation, extended frames and MPU traps in a floating-point context; 5 crash and 10 ambiguous-key recordings; 5 traces equal QEMU's state for state with S0-S31 and FPSCR; IRQS corruptions caught | `scripts/replay-irq-test.py --fpu` |
| FPU probe (M7) | 1,600 floating-point edge cases and 10 implementation-defined behaviours: QEMU and the emulator print the same lines as `firmware/common/fp_probe_expected.txt`, which the board is checked against | `scripts/fp-probe-test.py` |
| Replay with DMA (M7) | A buffer written behind the CPU's back (a script writes it through QEMU's GDB stub at random moments): 10 of 10 runs replay exactly; changing any of 20 recorded DMA loads, or dropping the DMAR chunk, makes replay fail | `scripts/replay-dma-test.py` |
| FreeRTOS (M8) | A FreeRTOS demo (four tasks, three queues, a timer interrupt that yields, the tick), recorded from a task: 20 of 20 QEMU runs replay exactly; for 2 runs QEMU's trace equals the replay state for state across context switches; re-signed corruptions detected | `scripts/replay-rtos-test.py` |
| FreeRTOS threads in GDB (M8) | `info threads` lists the demo's five tasks with their states; `bt` in a blocked task reaches its function; every waiting task's registers, read from its stack, equal the core's when it resumes | `scripts/gdb-rtos-test.py` |
| FreeRTOS race (M8) | `backstep why` on `rtos_race.c` finds the lost update between two tasks: the read in one, the other's overwritten writes, the stale store, each attributed to its task | `scripts/why-test.py --rtos-race` |
| Flight recorder (M9) | The M4 workload under the flight recorder, the history wrapping many times: 20 + 20 (hard float) runs replay exactly; crashes; recordings written after a reset replay; watchdog resets without a stop are recovered as open ends that replay every event up to the reset (also before the rings first wrap), in GDB too; damaged events or store, and an overflowed segment, are refused; QEMU's trace equals the replay from a late checkpoint (4 runs, a watchdog one included); the recorder's RAM from the linker map within budget; a trapped load within M1's cost + 5%, a checkpoint within 10 instructions per byte | `scripts/replay-flight-test.py` |
| Flight recorder under FreeRTOS (M9) | The M8 demo's monitor task runs the flight recorder, checkpoints from its own stack: 5 of 5 recordings of the last stretch (heap and tasks included) replay exactly | `scripts/replay-flight-test.py --rtos-elf` |
| Flight recorder on the Nucleo image (M9) | The NUCLEO-F411RE flight image on QEMU netduinoplus2: a stopped recording sent after a software reset replays exactly; one a reset cut short is recovered with an open end and replays; the recorder's RAM from the map | `scripts/qemu-nucleo-irq-smoke.py --flight` |
| mkdbg bundles (M10) | mkdbg's own sample bundle and a probe crash report as mkdbg's tests write one read as mkdbg's readers read them (crash summary, timeline, verdicts, refusals); attaching a recording keeps mkdbg's bytes, its crash summary, timeline and members unchanged, and replaces rather than adds; the member uses no key mkdbg reads; `backstep mkdbg show`/`attach` end to end, damaged and missing recordings reported; crash reports in the probe's layout (signals, CFSR decoding within mkdbg's limit, the frame with the FP part and the alignment word, the backtrace heuristic); `export` and `check` on a recorded crash, changed dumps and refusals | `host/crates/backstep-mkdbg`, `host/crates/backstep-cli/tests/cli.rs` |
| mkdbg crash reports on QEMU (M10) | 9 crashes (soft-float, hard-float, flight recorder) exported; each is in the probe's layout and within mkdbg's limits, its pc is the one the fault handler saw, `check` agrees with the replay, and a changed pc, lr or r4 is reported | `scripts/mkdbg-test.py` |
| MCP server (M11) | Both protocol eras (each legacy version's handshake and what its results carry; 2026-07-28's `server/discover`, version error and required metadata); JSON-RPC errors, notifications and batches; tool errors for bad arguments; the timeline and `why` equal the query library's; steps both ways, watchpoints finding every write, breakpoints on functions and addresses; every result conforms to its output schema | `host/crates/backstep-mcp/tests/server.rs` |
| MCP scripted client on QEMU (M11) | A client starts `backstep mcp` as a 2025-11-25 host and as a 2026-07-28 host: the timeline equals `backstep timeline --json`'s, the crash's HardFault is found; the example bugs and the FreeRTOS race are answered as `backstep why --json` answers them; 2000 single steps and steps at 40 random positions, both ways, each state equal to `backstep replay --trace`'s; running back to the corrupting store and forwards to its line; over 1,500 line steps (`line` and `line_over`, both ways), each stop equal to an independent implementation's from the trace and `arm-none-eabi-addr2line`; `list_tasks`; errors and exit over a real pipe | `scripts/mcp-test.py` |
| Fuzzing (M12) | Five targets: the recording parser (round trip of what parses), the replay engine on recordings that parse (and a timeline's seek and step back), the serial text form (round trip), mkdbg bundles (attaching keeps what mkdbg reads), MCP requests (one well-formed reply with the request's id). Mutants are made from bytes and from the format's structure, with checksums re-signed; brief runs in `cargo test` on every platform, 60 s per target with overflow checks in `scripts/ci.sh` and Linux CI, the seed from the commit | `host/crates/backstep-fuzz` |
| Quick start (M12) | The README's quick start block run as written (with a fresh build directory and install root, the files of the commit under test): it succeeds within 300 s building from scratch, the replay passes, `why` names the overrunning store, and the output the README shows is what it prints; the committed ELF holds no build path; the demo built and recorded afresh gives the same answer | `scripts/quickstart-test.py` |
| Docs site (M12) | The site builds from the Markdown; every internal link resolves to a file and every `#anchor` to a heading of its page; every page in `docs/` and `docs/adr/` is in the navigation; a self-test pins the rendering of each Markdown construct and that broken links are reported | `scripts/docs-site.py` |
| Signed releases (M12) | The release dry run (pull requests that change the workflow or the changelog) signs every archive and `SHA256SUMS` and verifies each signature with `gh attestation verify --signer-workflow` | `.github/workflows/release.yml` |
| Open ends (M9) | Recordings cut from a QEMU recording with an open end replay the full recording's states up to the first load not recorded; version 5 round-trips and is checked (an open end needs version 5 and no end state) | `host/crates/backstep-replay/tests/timeline.rs`, `tests/format.rs` |
| Flight recorder logic (M9) | Snapshot packing: random streams in a wrapping ring round-trip, ratios on zeros, fills and literals, refused room, truncated or bad items; interrupt rings: wrap, room callback, drops, the look-back floor | `recorder/tests/test_pack.c`, `recorder/tests/test_irq_record.c` |
| FreeRTOS on the Nucleo image (M8) | The NUCLEO-F411RE FreeRTOS image records 20 runs from a task on QEMU netduinoplus2; all replay exactly | `scripts/qemu-nucleo-irq-smoke.py --rtos` |
| STM32 HAL and CubeIDE (M7) | A CubeMX-style project using ST's HAL (clocks, GPIO, UART interrupt reception with the `ATOMIC_` macros, timer interrupts with an FP callback, `HAL_Delay`), built with CubeIDE's Debug and Release options, records 5 runs on QEMU netduinoplus2 and all replay exactly | `examples/stm32cubeide-nucleo-f411re`, `scripts/qemu-nucleo-irq-smoke.py --cube` |
| Recorder without FPU code | In a hard-float image, no recorder function except `bs_snapshot_take` contains a floating-point instruction (the capture code runs inside exceptions replay does not run) | `scripts/check-recorder-no-fpu.py` |
| Replay with interrupts on the Nucleo image | The NUCLEO-F411RE interrupt image (SysTick, TIM3, TIM4) records 20 runs and a crash run on QEMU netduinoplus2 and sends them over USART2; the bench script replays every one exactly | `scripts/qemu-nucleo-irq-smoke.py` |
| Capture stack bounds | The capture code (MPU-trap handler, interrupt stub, snapshot) uses no more stack than it zeroes, at -O0, -O2 and -Os; the stubs and replay agree with the macros | `scripts/check-stack-usage.py` |
| GDB sessions (M5) | 30 scripted gdb-multiarch sessions against `backstep gdb` on five QEMU recordings: registers equal the forward trace after steps, reverse steps and jumps; breakpoints, watchpoints (write, read, access), finish/reverse-finish, next/reverse-next, step/reverse-step; a reverse watchpoint stops on the store that corrupted memory (`demo_overrun.c`); GDB over TCP with `target extended-remote` (as IDEs connect); the protocol over TCP with no-ack mode and Ctrl-C | `scripts/gdb-test.py` |
| Queries (M6) | `backstep why` traces three example bugs recorded on QEMU to the source lines marked in them (an overrun in an interrupt handler, a task stack overflow, a lost update between main code and an interrupt); `backstep timeline` lists every recorded interrupt and a crash's fault, cause and the call before it; `--at`, raw addresses, lookup errors | `scripts/why-test.py` |
| Query logic | The lost-update rule (stale read, re-read, blind write, one context); `why` and the timeline on the checked-in fixture recording without debug information | `host/crates/backstep-query` |
| Timeline and protocol | Every route to a position (random jumps, steps back across interrupts and checkpoints) gives the forward replay's state; breakpoints and watchpoints in both directions; the GDB protocol packet by packet (from a checked-in recording, on every platform) | `host/crates/backstep-replay/tests/timeline.rs`, `host/crates/backstep-gdb/tests/protocol.rs` |
| Replay on the Nucleo image | The NUCLEO-F411RE recorder image, run on QEMU netduinoplus2, sends its recording over USART2; the bench script rebuilds and replays it; the replay equals QEMU's trace instruction for instruction | `scripts/qemu-nucleo-replay-smoke.py` |
| Recording format | Write/parse round trip; every single-bit flip and every truncation of a recording rejected | `host/crates/backstep-replay/tests` |
| Emulator coverage | Lines of the decoder, exception model and floating-point unit executed by the tests: at least 90% | `scripts/emu-coverage.sh` |
| Floating-point arithmetic | 300,000 random edge-biased operands per operation equal the host's IEEE results (round to nearest); flags, rounding modes, FZ, DN, fixed point and half precision on fixed cases | `host/crates/backstep-emu/src/fpu.rs` |
| Emulator unit tests | Stop conditions, UNPREDICTABLE encodings, alignment faults, branch offsets beyond the test image, privilege, stack-pointer banking, exclusive-monitor failures, rollback on faults, instruction-fetch bus errors, escalation, lockup, the replay interrupt API, unsupported cases, ELF loading, copy-on-write memory pages and watched accesses; for the FPU: NOCP before decoding, privileged-only access, UNDEFINED encodings, the floating-point context (FPCA, FPDSCR), extended frames, lazy preservation and lazy returns, alignment and a stopped VLDM | `host/crates/backstep-emu` |
| Hardware-in-the-loop | Real chip behaviour: clocks, timing, LED, replay vs real dumps | `scripts/hil/` |
| HIL script self-tests | The hardware scripts give correct verdicts (simulated board) | `scripts/hil/test_hil_scripts.py` |

## Running the tests

```bash
scripts/ci.sh            # everything
scripts/ci.sh rust       # host tools only
scripts/ci.sh recorder   # recorder unit tests
scripts/ci.sh firmware   # firmware builds, QEMU tests, HIL script self-test
```

## How QEMU tests report results

Test firmware prints `PASS <name>` / `FAIL <name>` lines on the emulated
UART, then `RESULT PASS` or `RESULT FAIL`, and exits QEMU through Arm
semihosting with a matching exit code. `scripts/qemu-run.sh` requires both
a zero exit code and the `RESULT PASS` line, and enforces a timeout.

## Hardware tests

Scripts in `scripts/hil/` drive a real board over its serial port and
print a report block to paste into the pull request or into
[HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md). Each script has a
self-test that replays good and bad serial output through a
pseudo-terminal, so its verdicts are themselves verified in CI.
