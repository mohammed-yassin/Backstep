# Hardware verification

Automated tests run in CI on every pull request. A few acceptance
criteria can only be confirmed on a real board; they are tracked here.
Each entry has a script that prints a report block to paste below.

**Board:** ST NUCLEO-F411RE (STM32F411RE).

| Milestone | Check | Script | Status |
|-----------|-------|--------|--------|
| M0 | Blinky boots from flash, LED LD2 blinks at 1 Hz, console at 115200 baud, heartbeat period 1.000 s, on-target CRC-32 correct | `scripts/hil/m0_nucleo_f411re.py` | Pending |
| M1 | MPU trap on real STM32F411 registers: all load forms, stores, interrupts at priority 0x80 and 0, trapped console; cycles per trapped load (DWT) | `scripts/hil/m1_nucleo_f411re.py` | Pending |
| M2 | Exclusive monitor: LDREX/STREX and CLREX behave as required; measure STREX to another address, of another size, after a plain store and after an exception | `scripts/hil/m2_nucleo_f411re.py` | Pending |
| M3 | Record polling code reading real STM32F411 registers, send the recording over the UART, replay it on the PC: every load reproduced, end registers and RAM checksum equal | `scripts/hil/m3_nucleo_f411re.py` | Pending |
| M4 | Nested interrupts from 3 sources (SysTick, TIM3, TIM4) at random rates recorded on the board: 20 of 20 runs replay exactly on the PC, plus a run ended by a HardFault | `scripts/hil/m4_nucleo_f411re.py` | Pending |
| M7 | The STM32CubeIDE HAL example (Debug and Release builds), with Backstep's six setup lines: 5 of 5 runs replay exactly, each interrupted by SysTick and TIM2 | `scripts/hil/m7_cube_nucleo_f411re.py` | Pending |
| M7 | DMA: 10 runs of 16 DMA2 memory-to-memory transfers into a registered buffer, read while and after each transfer and from SysTick interrupts, replay exactly | `scripts/hil/m7_dma_nucleo_f411re.py` | Pending |
| M7 | Floating point on the STM32F411's FPU gives the emulator's results and FPSCR flags (1,600 cases), including the 10 behaviours where the emulator follows QEMU; 20 hard-float recordings with FP work in the main code and handlers replay exactly, plus a crash run | `scripts/hil/m7_nucleo_f411re.py` | Pending |
| M8 | FreeRTOS (four tasks, queues, TIM3 interrupt, tick): 20 of 20 runs recorded from a task replay exactly, each interrupted by the tick and TIM3 | `scripts/hil/m8_nucleo_f411re.py` | Pending |
| M9 | Flight recorder: a stopped recording survives a software reset and replays exactly; one the independent watchdog cuts short is recovered (an open end) and replays; ring and checkpoint costs (DWT) | `scripts/hil/m9_nucleo_f411re.py` | Pending |

## M0: blinky on NUCLEO-F411RE

1. Build the firmware (or download the `firmware-<commit>` artifact from
   the CI run):
   ```bash
   make -C firmware
   ```
2. Plug in the Nucleo with a USB cable. A USB drive named `NODE_F411RE` appears.
3. Copy `firmware/build/nucleo-f411re/blinky.bin` onto that drive. The
   ST-LINK flashes it and resets the board. (Alternatively:
   `probe-rs download --chip STM32F411RETx firmware/build/nucleo-f411re/blinky.elf`.)
4. Install pyserial once: `pip install pyserial`.
5. Run the test with the board's serial port:
   ```bash
   python3 scripts/hil/m0_nucleo_f411re.py /dev/ttyACM0   # Linux
   python3 scripts/hil/m0_nucleo_f411re.py /dev/cu.usbmodem1234   # macOS
   python3 scripts/hil/m0_nucleo_f411re.py COM5           # Windows
   ```
6. Press the black RESET button when asked, answer the LED question, and
   paste the report block here.

**Report:** _not run yet_

## M1: MPU trap on NUCLEO-F411RE

Same procedure as M0, with a different image and script:

1. `make -C firmware`
2. Copy `firmware/build/nucleo-f411re/mmio_trap_hw.bin` onto the
   `NODE_F411RE` drive.
3. `python3 scripts/hil/m1_nucleo_f411re.py <serial-port>`
4. Press RESET when asked and paste the report block here. The measured
   "extra cycles per trapped load" also goes into
   [ADR 0003](adr/0003-peripheral-read-capture.md).

The test temporarily writes `GPIOB_AFRH` (PB8-PB15 alternate functions,
unused while those pins are inputs after reset) and restores it.

**Report:** _not run yet_

## M2: exclusive monitor on NUCLEO-F411RE

Same procedure, with `firmware/build/nucleo-f411re/exclusive_hw.bin` and
`scripts/hil/m2_nucleo_f411re.py <serial-port>`. The report includes a
table of the chip's STREX results next to the emulator's defaults and says
which emulator setting matches this chip; that result goes into
[ADR 0006](adr/0006-emulator.md) and decides the replay default for
STM32F4 recordings (M3).

QEMU's results for reference (STM32F405 model, printed by CI):
`other_address` fails, `other_size` succeeds, `plain_store` succeeds,
`exception` fails.

**Report:** _not run yet_

## M3: record on NUCLEO-F411RE, replay on the PC

1. `make -C firmware` and `(cd host && cargo build --release)`
2. Copy `firmware/build/nucleo-f411re/record_hw.bin` onto the
   `NODE_F411RE` drive.
3. `python3 scripts/hil/m3_nucleo_f411re.py <serial-port>`
4. Press RESET when asked. The board records TIM2 counter, GPIO input,
   USART status and RCC reads (the timer gives different values every
   run), then sends the recording as hex. The script saves it as
   `recording.bsr` and runs `backstep replay`, which must reproduce every
   load and the end registers and RAM checksum the board recorded. Paste
   the report block here.

Pressing or holding the blue user button during the run is fine (PC13
is read and changes the path taken). The same image and script run in
CI on QEMU's netduinoplus2 (`scripts/qemu-nucleo-replay-smoke.py`).
This check depends on the MPU trap working on the board (M1 check above).

**Report:** _not run yet_

## M4: interrupts recorded on NUCLEO-F411RE, replayed on the PC

1. `make -C firmware` and `(cd host && cargo build --release)`
2. Copy `firmware/build/nucleo-f411re/record_irq_hw.bin` onto the
   `NODE_F411RE` drive.
3. `python3 scripts/hil/m4_nucleo_f411re.py <serial-port>`
4. Press RESET when asked. The board records 20 runs in which SysTick
   (priority 0x40), TIM3 (0x80) and TIM4 (0xC0) interrupt the main code
   at random rates and nest, then a 21st run that the SysTick handler
   crashes on purpose (a corrupted function pointer; the HardFault ends
   the recording). It sends every recording as hex; this takes about two
   minutes. The script saves them as `run-<n>.bsr` and replays each with
   `backstep replay`. Every one must reproduce every interrupt at its
   recorded position, every load, and the end registers and RAM checksum.
   Each of the 20 runs must have been interrupted by all three sources,
   and some interrupts must have nested. Paste the report block here.

The same image and script run in CI on QEMU's netduinoplus2
(`scripts/qemu-nucleo-irq-smoke.py`). QEMU's STM32 timer model fires
TIM3 and TIM4 mostly in the first run, so there the three sources are
required over all runs together; the board must show them in every run.
This check depends on the MPU trap (M1) and the M3 replay working on the
board.

**Report:** _not run yet_

## M7: floating point on NUCLEO-F411RE

1. `make -C firmware` and `(cd host && cargo build --release)`
2. Copy `firmware/build/nucleo-f411re/record_irq_hw_fp.bin` onto the
   `NODE_F411RE` drive. This is the M4 interrupt image built hard-float,
   as STM32CubeIDE builds it: the main code and the SysTick and TIM4
   handlers do floating-point work, TIM3's does not (so it returns
   without ever preserving the interrupted FP state).
3. `python3 scripts/hil/m7_nucleo_f411re.py <serial-port>`
4. Press RESET when asked (about two minutes). The board records the 20
   runs, then runs the floating-point probe (`firmware/common/fp_probe.c`)
   and prints one line per case, then records the crash run. The script
   compares every probe line with `firmware/common/fp_probe_expected.txt`
   and checks the recordings as the M4 script does. Paste the report
   block here.

The expected file is QEMU's output, and CI checks that the emulator gives
exactly the same lines (`make -C firmware fp-probe-test`), so a line the
board prints differently is a place where the emulator differs from the
chip. The probe has two kinds of lines:

- `FP <op> <mode> <i> <j> <result> <fpscr>`: 1,600 cases. VADD, VMUL,
  VDIV, VFMA, VSQRT and the VCVT forms (integer, fixed point, half
  precision) on zeros, infinities, a quiet and a signalling NaN, the
  smallest denormal, the largest normal, 1 and 1/3, in four FPSCR
  settings (round to nearest; towards minus infinity with flush-to-zero;
  towards plus infinity with default NaN; towards zero with the
  alternative half-precision format). The architecture defines all of
  these exactly; a difference is an emulator bug.
- `FPX <name> <value>`: 10 behaviours where the architecture leaves room
  and the emulator does what QEMU does
  ([ADR 0012](adr/0012-floating-point.md)):

| Line | QEMU and the emulator | The question for the chip |
|------|-----------------------|---------------------------|
| `new-context-fpscr` | `00C00000`: a new FP context (ASPEN set, FPCA clear) sets all of FPSCR from FPDSCR | The pseudocode copies only bits 26:22, which would give `F0C0009F` |
| `ahp-negative-nan` | `00008000`: with AHP, a NaN converts to a zero with the NaN's sign | Sign kept or not |
| `vmov-to-scalar`, `vmov-from-scalar` | `12345678`, `CAFEF00D`: `VMOV.32 Dd[x], Rt` and `VMOV.32 Rt, Dd[x]` execute | The GNU assembler refuses them for FPv4-SP; does the chip take them as UNDEFINED? (Then the probe stops in a HardFault.) |
| `fixed-to-float-rounding` | `4B800001`: VCVT from fixed point rounds to nearest even with FPSCR set to round towards zero | The manual's pseudocode rounds to nearest here too; the chip confirms it (towards zero would give `4B800000`) |
| `immediate-stacking-s0` | `00000000`: after an extended frame is stored at once (LSPEN clear), S0-S15 read as zero in the handler | UNKNOWN in the architecture |
| `lazy-entry-fpccr` | `C0000419`: at a lazy entry with the UsageFault enabled at a higher priority, FPCCR has UFRDY (bit 10) set | Bit 10 is reserved in ARMv7-M, so probably `C0000019` on the chip |
| `lazy-preserved-s0` | `40000000`: the handler's first FP instruction preserves the state, then reads the interrupted S0 | Architectural; checks lazy preservation works |
| `faulting-vldr-exc-return`, `faulting-vldr-cfsr` | `FFFFFFE9`, `01000000`: an unaligned VLDR with no FP context still creates one (sets FPCA) before it faults, so the UsageFault frame is extended | Whether the FP check's effects remain when the instruction faults |

What to do with a difference: an `FP` line is a bug to fix in
`host/crates/backstep-emu/src/fpu.rs` or `cpu/vfp.rs`. An `FPX` line means
the emulator should follow the chip there instead of QEMU: change it, keep
QEMU's behaviour out of the differential test for that case (as with
UFRDY), and update the expected file with the chip's value
(`scripts/fp-probe-test.py --update` writes QEMU's; edit the line by
hand). A recording whose replay diverges is a replay bug, as for M4.

The same image and script run in CI on QEMU's netduinoplus2
(`scripts/qemu-nucleo-irq-smoke.py --fpu`; its STM32F405 has the same
FPU). This check depends on the M4 check passing.

**Report:** _not run yet_

## M7: DMA on NUCLEO-F411RE

1. `make -C firmware` and `(cd host && cargo build --release)`
2. Copy `firmware/build/nucleo-f411re/record_dma_hw.bin` onto the
   `NODE_F411RE` drive.
3. `python3 scripts/hil/m7_dma_nucleo_f411re.py <serial-port>`
4. Press RESET when asked (under a minute). Each of 10 runs makes 16
   transfers with DMA2 stream 0, memory to memory: 32 words of TIM1's
   free-running counter into the buffer `g_dma`, which the program
   registers with `bs_record_dma_buffer()`. The main code reads the
   buffer while a transfer runs and after it, with LDR, LDRB, LDRH, LDM
   and LDRD, and SysTick interrupts read it too. The script replays every
   recording: each must reproduce every load from the buffer, the end
   registers and the RAM checksum. Every run must complete its 16
   transfers and be interrupted. Paste the report block here.

What this adds to CI's checks ([ADR 0013](adr/0013-dma-buffers.md)): a
real DMA controller, whose writes can land between any two CPU
accesses, including the ones of an LDM. CI plays the DMA through QEMU's
GDB stub (`make -C firmware replay-dma-test`), and runs this image on
QEMU's netduinoplus2, which has no DMA model, so its transfers never
complete there (`scripts/qemu-nucleo-irq-smoke.py --dma`). This check
depends on the M1 and M4 checks passing.

**Report:** _not run yet_

## M7: the STM32CubeIDE HAL example on NUCLEO-F411RE

1. `scripts/fetch-stm32cube.sh`, then
   `make -C examples/stm32cubeide-nucleo-f411re` and
   `(cd host && cargo build --release)`. Or import the example's sources
   into STM32CubeIDE as [docs/CUBEIDE.md](CUBEIDE.md) describes and build
   there.
2. Copy `examples/stm32cubeide-nucleo-f411re/build/Debug/example.bin` onto
   the `NODE_F411RE` drive.
3. `python3 scripts/hil/m7_cube_nucleo_f411re.py <serial-port>`
4. Press RESET when asked. The program records 5 runs of HAL code
   (HAL_Delay, TIM2 interrupts with an FP callback, GPIO, USART2 with
   interrupt reception armed). It sends each, and the script replays
   them. Every run must replay exactly and be interrupted by SysTick and
   TIM2. Paste the report block here.
5. The same with `build/Release/example.bin` and `--release`.

What this adds to CI's run on QEMU ([ADR 0014](adr/0014-stm32-hal-and-cubeide.md)):
the real RCC, GPIO and timer. QEMU does not model the RCC (the example
keeps the reset clock, HSI 16 MHz, there) or the GPIO. This check depends
on the M4 check passing.

**Report:** _not run yet_

## M8: FreeRTOS on NUCLEO-F411RE

1. `scripts/fetch-freertos.sh`, then
   `make -C firmware rtos FREERTOS=~/.cache/backstep/freertos-kernel` and
   `(cd host && cargo build --release)`
2. Copy `firmware/build/nucleo-f411re/record_rtos_hw.bin` onto the
   `NODE_F411RE` drive.
3. `python3 scripts/hil/m8_nucleo_f411re.py <serial-port>`
4. Press RESET when asked (about two minutes). Four FreeRTOS tasks run,
   with queues, TIM3's interrupt sending from its handler, and the 1 kHz
   tick. The monitor task records 20 runs and sends each. Every run must
   replay exactly and be interrupted by the tick and TIM3. Paste the
   report block here.

CI runs the same image on QEMU's netduinoplus2
(`scripts/qemu-nucleo-irq-smoke.py --rtos`). QEMU's STM32 timer model
fires TIM3 mostly in the first runs, so there TIM3 is required over all
runs together. This check depends on the M4 check passing.

**Report:** _not run yet_

## M9: Flight recorder on NUCLEO-F411RE

1. `make -C firmware` and `(cd host && cargo build --release)`
2. Copy `firmware/build/nucleo-f411re/record_irq_hw_flight.bin` onto the
   `NODE_F411RE` drive.
3. `python3 scripts/hil/m9_nucleo_f411re.py <serial-port>`
4. Press RESET when asked. The test takes a few seconds and crosses two
   resets:
   - The DWT cycle counter measures a trapped load (plain log and ring)
     and a checkpoint.
   - The M4 interrupt work runs under the flight recorder until its
     history has wrapped. The recording is stopped, then the chip resets
     from software.
   - After the restart that recording is sent. It must replay exactly,
     end state included.
   - Then the work runs again, with the independent watchdog started and
     never fed. After the IWDG reset, what the recorder kept is sent: an
     open-ended recording (format 5) that must replay every recorded
     event.
   - RCC_CSR must say that the IWDG reset the chip.
   - A trapped load may cost at most 5% more in the ring than in a plain
     log. A checkpoint may cost at most 20 cycles per byte of RAM.

   Paste the report block here.

CI runs the same image on QEMU's netduinoplus2
(`scripts/qemu-nucleo-irq-smoke.py --flight`). QEMU has neither the DWT
counter nor an IWDG, so there the costs are not checked, and the image
resets itself after a second. This check depends on the M1 and M4 checks
passing.

**Report:** _not run yet_
