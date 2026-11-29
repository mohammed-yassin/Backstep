# Backstep in an STM32CubeIDE project

This guide adds Backstep to a project that STM32CubeIDE (or STM32CubeMX)
generated for an STM32F4, such as the NUCLEO-F411RE. It takes **six lines**:
one in the linker script, one in the HAL configuration, and four in
`main.c`. Then you record a stretch of your program on the board and
debug it on the PC, backwards and forwards (`backstep gdb`, `backstep
why`).

A complete project, laid out as CubeMX generates one, is in
[`examples/stm32cubeide-nucleo-f411re`](../examples/stm32cubeide-nucleo-f411re).
It uses the HAL as generated code does (clocks, GPIO, a UART with
interrupt-driven reception, a timer interrupt, `HAL_Delay`, floating point
in a callback). CI builds it with ST's HAL as CubeIDE builds it, in the
Debug and the Release configuration, and replays its recordings exactly.

## 1. Add the recorder to the project

Copy Backstep's `recorder` folder into the project, for example as
`Backstep/` next to `Core/`. Then, in the project's properties:

- **C/C++ General > Paths and Symbols > Source Location:** add
  `Backstep/src`. It builds with the rest of the project, with CubeIDE's
  flags (hard float included).
- **C/C++ Build > Settings > MCU GCC Compiler > Include paths:** add
  `Backstep/include`.

These are project settings, not lines of code.

## 2. The six lines

**Linker script** (`STM32F411RETX_FLASH.ld`, inside `SECTIONS`, right after
the `.bss` section). This is the recorder's own memory, outside what it
records:

```ld
  .backstep (NOLOAD) : { . = ALIGN(8); _sbackstep = .; *(.backstep) . = ALIGN(8); _ebackstep = .; } >RAM
```

**`Core/Inc/stm32f4xx_hal_conf.h`**, at the end, before the final `#endif`:

```c
#include "backstep_hal.h"
```

The HAL's UART driver changes registers with LDREX/STREX
(`ATOMIC_SET_BIT`), and a recorded peripheral access cannot be exclusive.
This header makes those macros mask interrupts around a plain
read-modify-write instead, which is as atomic on one core.

**`Core/Src/main.c`**, inside the USER CODE sections, so CubeMX keeps them
when it regenerates the file:

```c
/* USER CODE BEGIN Includes */
#include "backstep_cube.h"
/* USER CODE END Includes */

  /* USER CODE BEGIN 2 */
  bs_cube_record_start();          /* the recording starts here */
  /* USER CODE END 2 */

  /* ... the code you want to record ... */

  bs_cube_record_stop();           /* ... and ends here */
  bs_cube_send_uart(&huart2);      /* sends it over the ST-LINK's virtual COM port */
```

Nothing else changes: not `stm32f4xx_it.c`, not the startup file.
`bs_cube_record_start()` copies the vector table to RAM and moves VTOR
there. In the copy, MemManage and HardFault go to the recorder's MPU trap,
and SysTick and every device interrupt pass through one recording stub
before the handler CubeMX generated.

**If the program uses DMA to receive**, register each buffer the DMA
writes (one line per buffer, before `bs_cube_record_start()`). A buffer
must be a power of two of at least 32 bytes, aligned to its size
([ADR 0013](adr/0013-dma-buffers.md)):

```c
static uint8_t rx_buffer[256] BS_DMA_BUFFER(256);
bs_record_dma_buffer(rx_buffer, sizeof rx_buffer);
```

Buffers the DMA only reads from (transmit buffers) need nothing.

## 3. Record and replay

1. Build and flash as usual. Open the ST-LINK's virtual COM port at
   115200 baud and save what the board prints, for example with
   `python3 -m serial.tools.miniterm --raw <port> 115200 > capture.txt`.
   The recording arrives as hex between `BSREC BEGIN` and `BSREC END`.
2. Turn the text back into a file and replay it:

   ```console
   $ backstep import capture.txt
   ./recording.bsr: 10424 bytes
   $ backstep replay Debug/<project>.elf recording.bsr
   replay: PASS
   $ backstep gdb Debug/<project>.elf recording.bsr      # then: target remote :3333
   ```

   `backstep import` checks each recording's length and CRC-32. A program
   that sends several, each after a `BSREC RUN <n>` line (as the example
   does), gets `run-<n>.bsr` files.

   The `.elf` must be the exact build that recorded: replay checks the
   firmware's CRC-32.

## Sizes and limits

The recorder's buffers are static and sized by macros, which you can set
under **Preprocessor > Defined symbols**:

| Macro | Default | What |
|-------|---------|------|
| `BS_CUBE_LOG_EVENTS` | 1024 | peripheral (and DMA buffer) loads, 16 bytes each |
| `BS_CUBE_IRQ_EVENTS` | 256 | interrupts, 84 bytes each |
| `BS_CUBE_STACK_BYTES` | 4096 | top of the stack recorded |
| `BS_CUBE_RAM_BYTES` | 16384 | copy of `.data`, `.bss` and that stack |

With the defaults the recorder takes about 54 KB of RAM. A recording that
outgrows a buffer is reported as `BSREC NONE loads … dropped …`. Record a
shorter stretch or raise the macro.

- The recording holds `.data`, `.bss` and the top `BS_CUBE_STACK_BYTES` of
  the stack. Memory from `malloc()` is not in it. The recorded code must
  not read heap memory written before the recording started.
- The application must not use the MPU while recording; the recorder owns
  it.
- A fault the recorder does not expect (a real HardFault) stops the core
  at a `BKPT`, where a debugger shows it.
- Exclusive accesses (LDREX/STREX) to a peripheral, other than through the
  HAL macros, stop the core with `BS_MMIO_FATAL_UNSUPPORTED_INSN`.
- Interrupt-driven code works at every priority. Code at priority 0 or
  above is recorded through the HardFault path (ADR 0003).
- The example's clock is HSI at 16 MHz. Faster clocks (the PLL) work the
  same on the board. QEMU, used in CI, does not model the STM32's RCC.

## Other STM32F4 parts

The NUCLEO-F411RE is the target replay knows by default
(`BS_CUBE_TARGET`, the memory map `backstep replay` uses). Other STM32F4
parts need their memory map added to `host/crates/backstep-replay/src/target.rs`.

## The flight recorder

To record all the time and keep the last stretch across a reset
(`backstep_flight.h`), add the `.noinit_backstep` line after `.backstep`
in the linker script and see [FLIGHT.md](FLIGHT.md).
