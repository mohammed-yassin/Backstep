# ADR 0014: STM32 HAL and STM32CubeIDE projects

**Status:** Accepted (M7, part 6)

## Context

M7 asks that STM32 HAL and STM32CubeIDE projects work, and that adding
Backstep to one take at most 10 lines of setup. The lower-level API
(`backstep_record.h`) asks a program for much more:

- a `struct bs_record_config` with linker symbols and buffers;
- MemManage and HardFault pointed at the MPU trap;
- every interrupt entered through a `BS_IRQ_STUB` written for it;
- the `.backstep` section, zeroed at startup.

A CubeIDE project's code is generated, and the files CubeMX regenerates
(`stm32f4xx_it.c`, the startup file) should not have to change. Two HAL
details also matter. The UART driver changes registers with
`ATOMIC_SET_BIT`, which is LDREX/STREX. And CubeIDE builds hard-float,
`-O0` (Debug) or `-Os` (Release), against newlib-nano.

## Decision

**`backstep_cube.h` / `cube.c`.** `bs_cube_record_start()`,
`bs_cube_record_stop()` and `bs_cube_send()` (or `bs_cube_send_uart()`
with a HAL UART) do the rest:

- **Configuration from the symbols every CubeIDE linker script defines**
  (`_sdata`, `_ebss`, `_sidata`, `_edata`, `_estack`). The image runs from
  the vector table to the end of the `.data` initialisers. The buffers are
  static in `.backstep`, sized by `BS_CUBE_*` macros.
- **A vector table in RAM.** At the first start, the table VTOR points to
  (flash, VTOR 0 included) is copied into a 512-byte-aligned array in
  `.bss`. In the copy, HardFault and MemManage go to the trap, and SysTick
  and every device interrupt go to one stub, `BS_IRQ_DISPATCH`. The stub
  records the context exactly as `BS_IRQ_STUB` does, then branches to the
  original handler, `table[IPSR]`. VTOR is moved to the copy. Because the
  copy is in `.bss`, the snapshot holds it, and replay takes interrupts
  through it as the chip did. `stm32f4xx_it.c` stays as CubeMX wrote it.
  SVC and PendSV keep their handlers (replay reproduces them), and so do
  NMI and the other faults.
- **`.backstep` zeroed by a constructor.** CubeIDE's startup file zeroes
  only `.bss`, but it calls `__libc_init_array`, so a constructor in
  `cube.c` zeroes `_sbackstep` to `_ebackstep` before `main()`.
- **PRIMASK kept across `bs_cube_record_stop()`.** `bs_record_end()`
  leaves interrupts masked. Recording again from code that expects them
  enabled (`HAL_Delay`) would hang, so the stop restores the caller's
  PRIMASK.

**`backstep_hal.h`**, included at the end of `stm32f4xx_hal_conf.h`,
redefines the CMSIS `ATOMIC_*` macros: a read-modify-write with interrupts
masked, which on one core is as atomic, instead of LDREX/STREX. Emulating
exclusives in the trap was considered and rejected:

- The trap is an exception, and exception entry and return clear the
  local monitor (ARMv7-M A3.4.4). So the STREX after an emulated LDREX
  always fails.
- Whether such a failing STREX still faults on an MPU-protected address
  is IMPLEMENTATION DEFINED, and QEMU does not fault.
- So the macro's retry loop would spin forever, or the trap would have to
  emulate the whole sequence.

**`backstep import`** turns the text a board sends (`BSREC BEGIN` … `BSREC
END`, optionally after `BSREC RUN <n>`) back into `.bsr` files, checking
each one's length and CRC-32. Then a user needs no Python script.

The setup is then six lines (`docs/CUBEIDE.md`): the `.backstep` line in
the linker script, `#include "backstep_hal.h"`, `#include
"backstep_cube.h"`, the start, the stop and the send. Adding the recorder's
sources and include path is a project setting. Each DMA receive buffer
adds one line (`bs_record_dma_buffer`).

## Consequences

- The recorder takes about 54 KB of RAM with the default sizes (on a
  128 KB STM32F411). Smaller parts need smaller `BS_CUBE_*` values.
- Heap memory is not in the snapshot.
- Once recording has started, every interrupt passes through the stub,
  even outside a recording. The stub records nothing then, but still
  costs a few dozen cycles per interrupt.
- Exclusive accesses to peripherals other than through the HAL macros
  still stop the core.
- `BS_CUBE_TARGET` defaults to the NUCLEO-F411RE. Another part needs its
  memory map in `backstep-replay`.

## How it is tested

`examples/stm32cubeide-nucleo-f411re` is laid out as CubeMX generates a
project: `Core/Inc`, `Core/Src`, the startup file and system file from
ST's CMSIS device package, a CubeIDE-style linker script. It uses the HAL:
clocks, GPIO, USART2 with `HAL_UART_Receive_IT` (the `ATOMIC_` macros),
TIM2 interrupts with an FP callback, and `HAL_Delay`.

- CI fetches ST's HAL (`scripts/fetch-stm32cube.sh`, pinned commits) and
  builds the example with CubeIDE's Debug and Release options.
- CI runs both builds on QEMU's netduinoplus2. 5 of 5 recordings of each
  replay exactly (`qemu-nucleo-irq-smoke.py --cube`).
- On the board: `scripts/hil/m7_cube_nucleo_f411re.py`, queued in
  `docs/HARDWARE_VERIFICATION.md`.
