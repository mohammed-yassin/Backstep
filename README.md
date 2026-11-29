# Backstep

**A rewind button for microcontroller firmware.** Record what your firmware
did on the real chip, then replay that exact execution on your PC and step
*backwards* from a crash to the line that caused it.

![Finding the store that corrupted a variable, by running backwards in GDB](docs/demo.gif)

*A real session ([how it is made](scripts/make-demo-gif.py)): an
interrupt handler overruns a buffer; after the failure, one reverse
watchpoint finds the store that did it. Walkthrough: [docs/GDB.md](docs/GDB.md).*

> **Status: v0.1.0, early.** Recording on Cortex-M4 (QEMU `mps2-an386`
> and the NUCLEO-F411RE image), exact replay with interrupts and crashes,
> and GDB with reverse execution all work and are tested in CI (see
> [TESTING.md](docs/TESTING.md)). The runs on a real board are queued for
> [hardware verification](docs/HARDWARE_VERIFICATION.md). Firmware that
> uses the FPU records and replays too, and so does FreeRTOS. Binaries: [releases](https://github.com/mohammed-yassin/Backstep/releases);
> what changed: [CHANGELOG](CHANGELOG.md); what comes next:
> [roadmap](docs/ROADMAP.md).

---

## Quick start: a first replay in 5 minutes

You need [Rust](https://rustup.rs) (1.85 or newer) and Git. The
repository comes with a firmware image and a recording of it failing, so
there is no board, Arm toolchain or emulator to set up for this.

<!-- quickstart: scripts/quickstart-test.py runs these commands as written -->
```bash
git clone https://github.com/mohammed-yassin/Backstep.git && cd Backstep
cargo install --locked --path host/crates/backstep-cli   # builds backstep: a few minutes
backstep replay examples/quickstart/firmware.elf examples/quickstart/crash.bsr
backstep why examples/quickstart/firmware.elf examples/quickstart/crash.bsr g_rx.limit
```
<!-- /quickstart -->

`replay` runs the recorded firmware again, instruction for instruction,
and checks that it does exactly what it did when recorded. `why` asks who
wrote `g_rx.limit` last. The answer is an interrupt handler overrunning
a buffer:

```text
g_rx.limit (volatile uint32_t, 4 bytes at 0x20000014) at position 39058: 0x00000164
last written:
  position     33673  write by IRQ8 handler
                      0x000001e2 in rx_isr at demo_overrun.c:81
                      0x0000012c -> 0x00000164
```

Next:
- Step backwards to that store in GDB
  ([walkthrough](docs/GDB.md); it needs `gdb-multiarch`):
  `gdb-multiarch examples/quickstart/firmware.elf -ex "target remote | backstep gdb --stdio examples/quickstart/firmware.elf examples/quickstart/crash.bsr"`,
  then `continue` (to the end), `watch g_rx.limit` and `reverse-continue`.
- Let an AI agent debug it: `backstep mcp examples/quickstart/firmware.elf examples/quickstart/crash.bsr`
  ([guide](docs/MCP.md)).
- Record your own firmware: [your STM32CubeIDE project](docs/CUBEIDE.md),
  or the examples under [Building and testing](#building-and-testing).

## Why

The hardest firmware bugs are the ones you can't reproduce: a HardFault
once a week in the field, memory corrupted by an interrupt that fired at
the wrong instant, a race that disappears as soon as you add a `printf`.
A crash dump shows *where* the firmware died, not *how it got there*.

Hardware trace tools that let you step backwards exist, but they need
trace pins your board may not have and cost thousands of dollars. Backstep
aims to give every embedded developer the same power for free, on ordinary
Cortex-M chips, using only a debug probe or a serial cable.

## How it works

A microcontroller program is deterministic once you know three things:

1. the **starting state** of RAM and CPU registers,
2. every **value read from a peripheral** (UART, timers, ADC, ...),
3. the **exact instruction** where each **interrupt** arrived (plus DMA data).

The small C99 **recorder** inside your firmware logs only those inputs.
The **host tools** (Rust) run the same firmware binary in a Cortex-M
emulator and feed it the recorded inputs, reproducing the run instruction
for instruction. Because every peripheral value comes from the recording,
the replay needs no peripheral models. A GDB server then lets you step and
continue backwards, and ask "who last wrote this variable?".

Checksums of the CPU state are recorded along the way. If the replay ever
disagrees with them, Backstep stops and says so: it never shows you a
history that did not happen.

See [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) for the full design.

## Repository layout

| Path | What it is |
|------|------------|
| `recorder/` | On-device recorder library (C99, no dependencies) |
| `host/` | Rust workspace: `backstep` CLI and `backstep-core` library |
| `tools/` | Optional Clang pass for compile-time capture |
| `firmware/` | Example and test firmware for QEMU and NUCLEO-F411RE |
| `examples/` | The quick start's firmware and recording; an STM32CubeIDE project (STM32 HAL) with Backstep added |
| `scripts/` | CI, QEMU and hardware-in-the-loop test scripts |
| `docs/` | Roadmap, architecture, testing strategy, design decisions |

## Install

Download `backstep` for Linux, macOS or Windows from the
[releases](https://github.com/mohammed-yassin/Backstep/releases) (each
archive also holds the GDB and VS Code guides), or build it from source:

```bash
cd host && cargo build --release      # host/target/release/backstep
```

Each release archive, and its `SHA256SUMS`, is signed: GitHub attests
that it was built by this repository's release workflow from the tagged
commit (Sigstore, no key to trust beyond GitHub's). Check a download with
the GitHub CLI before running it:

```bash
gh attestation verify backstep-v0.1.0-x86_64-unknown-linux-gnu.tar.gz --repo mohammed-yassin/Backstep
```

To record your own firmware, add the C99 recorder in `recorder/` to the
build; `firmware/targets/` has complete examples for QEMU and the
NUCLEO-F411RE. Debugging needs GDB with Arm support (`gdb-multiarch` or
`arm-none-eabi-gdb`).

## Building and testing

You need Rust (1.85 or newer), the Arm GNU toolchain
(`arm-none-eabi-gcc`), `qemu-system-arm`, Python 3 with `pyserial`, a
host C compiler, and (for the optional Clang capture pass) `clang` with
LLVM development files. On Ubuntu 24.04:

```bash
sudo apt-get install gcc-arm-none-eabi libnewlib-arm-none-eabi \
    qemu-system-arm python3-serial build-essential clang llvm-dev gdb-multiarch
```

Run every check exactly as CI does:

```bash
scripts/ci.sh
```

Build the firmware and try the CLI:

```bash
make -C firmware                  # QEMU and NUCLEO-F411RE images
make -C firmware qemu-test        # run the QEMU self-test
cd host && cargo run -p backstep-cli -- info   # host tool version and targets
```

Record a program on QEMU and replay it:

```bash
(cd host && cargo build --release)
qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -nographic \
    -semihosting-config enable=on,target=native,arg=w=2 \
    -kernel firmware/build/qemu-mps2-an386/replay_test.elf   # writes recording.bsr
host/target/release/backstep inspect recording.bsr
host/target/release/backstep replay firmware/build/qemu-mps2-an386/replay_test.elf recording.bsr
```

Or ask it who wrote a variable last, and see its interrupts and faults
([guide](docs/QUERIES.md)):

```bash
host/target/release/backstep why firmware/build/qemu-mps2-an386/replay_test.elf recording.bsr g_hash
host/target/release/backstep timeline firmware/build/qemu-mps2-an386/replay_test.elf recording.bsr
```

Debug the recording with GDB, forwards and backwards
([guide](docs/GDB.md)):

```bash
gdb-multiarch firmware/build/qemu-mps2-an386/replay_test.elf \
    -ex "target remote | host/target/release/backstep gdb --stdio firmware/build/qemu-mps2-an386/replay_test.elf recording.bsr"
(gdb) watch g_hash
(gdb) continue
(gdb) reverse-continue
```

### Your own STM32CubeIDE project

Six lines add Backstep to a project CubeMX generated: one in the linker
script, one in the HAL configuration, and the include, start, stop and
send in `main.c`. Guide: [docs/CUBEIDE.md](docs/CUBEIDE.md); a complete
example: [`examples/stm32cubeide-nucleo-f411re`](examples/stm32cubeide-nucleo-f411re).

### FreeRTOS

Recording works from a task; replay reproduces every task switch, GDB
shows the tasks as threads (`info threads`), and `backstep why` names the
task behind each access. Guide: [docs/FREERTOS.md](docs/FREERTOS.md).

### Flight recorder

`backstep_flight.h` records all the time in a fixed amount of RAM and
keeps the last stretch: a fault, an assertion or a watchdog reset can be
replayed afterwards, even after the chip has restarted. Guide:
[docs/FLIGHT.md](docs/FLIGHT.md).

### AI agents

`backstep mcp` is a Model Context Protocol server: an AI agent can read
the timeline, ask who wrote a variable, and step and run through a
recording, forwards and backwards. In Claude Code:
`claude mcp add backstep -- backstep mcp firmware.elf crash.bsr`. Guide:
[docs/MCP.md](docs/MCP.md).

### Supported hardware

| Board | Status |
|-------|--------|
| QEMU `mps2-an386` (Cortex-M4) | Reference target for automated tests |
| ST NUCLEO-F411RE (STM32F411RE) | First real board; [hardware test procedure](docs/HARDWARE_VERIFICATION.md) |

More Cortex-M boards follow once replay works end to end.

## Contributing

Contributions are welcome. Please read [CONTRIBUTING.md](CONTRIBUTING.md)
first: every change needs tests, and every pull request must pass
`scripts/ci.sh` and CI.

## Related projects

- [mkdbg](https://github.com/JialongWang1201/mkdbg): crash forensics and
  probe-free debugging for Cortex-M. `backstep mkdbg show` reads its
  incident bundles as mkdbg does, `backstep mkdbg attach` keeps a
  Backstep recording with an incident, `backstep mkdbg export` turns a
  recorded crash into the crash report mkdbg's probe writes, and
  `backstep mkdbg check` compares a crash report with the replay
  ([guide](docs/MKDBG.md)).
- [Renode](https://renode.io) and [QEMU](https://www.qemu.org): full-system
  emulators. Backstep replays real recordings instead of simulating
  peripherals.

## License

[MIT](LICENSE)
