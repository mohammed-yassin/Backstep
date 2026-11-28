# ADR 0013: DMA buffers

**Status:** Accepted (M7, part 5)

## Context

STM32 firmware moves most of its data with DMA: UART and SPI receive
buffers, ADC samples, memory-to-memory copies. A DMA controller writes RAM
behind the CPU's back. Replay runs only the CPU, so after a transfer the
replayed memory still holds the old bytes, and every value the program
computes from the buffer differs from the chip's. The recorder logs
peripheral loads (ADR 0003), but a load from RAM is not a peripheral
load.

Two ways were considered:

1. **Record the transfers.** Log each transfer's destination bytes when it
   completes, and have replay write them at the same position. This needs
   the position of the completion, which the CPU does not observe: a
   circular receive buffer is written word by word while the program
   reads it, and the program may read a half-written buffer on purpose
   (it reads NDTR to see how far the transfer is). Replay would have to
   know the controller's timing.
2. **Record what the CPU reads from the buffer.** Treat the buffer like a
   peripheral: trap every CPU access to it and log the loads. Replay then
   reads exactly what the CPU read, whenever the DMA wrote it.

## Decision

Option 2. The program names its DMA buffers before recording:

```c
static uint8_t rx[256] BS_DMA_BUFFER(256);
bs_record_dma_buffer(rx, sizeof rx);
```

- **Recorder.** Up to four buffers (`BS_DMA_REGIONS_MAX`), each a power of
  two of at least 32 bytes aligned to its size: each becomes an MPU region
  (1 to 4) with no access, like the peripheral region 0. The regions are
  armed at the end of the starting snapshot (the snapshot copies the
  buffer first) and disarmed by `bs_record_end()`. The trap handler
  emulates the access and logs each loaded word that lies in a trapped
  region, in address order, with the instruction's address; stores are
  performed and counted.
- **More instructions.** Code that reads a buffer uses LDM and LDRD
  (`memcpy`, structure copies), which no peripheral access did. The
  decoder (`thumb_ldst.c`) now also takes LDM/STM (16- and 32-bit,
  increment after and decrement before, with or without writeback) and
  LDRD/STRD (immediate offset, every indexing mode). It still refuses
  UNPREDICTABLE forms (a loaded base with writeback, SP or PC in the
  list, one register in a 32-bit list), exclusives and floating-point
  loads. A transfer that starts outside a trapped region and runs into
  one is performed whole; only the words inside are logged.
- **Format version 4** (ADR 0008) adds a `DMAR` chunk listing the
  buffers.
- **Replay.** The emulator's memory gets *device ranges*
  (`Memory::add_device`): the core's loads and stores there go to the
  replay bus, which answers loads from the log exactly as for
  peripherals (same instruction, address and size, in order), and the
  values are kept in memory as a shadow, so a debugger and `backstep why`
  see what the CPU saw.
- **The end checksum.** The DMA controller may still be writing the
  buffer when the recording ends, so the buffer's bytes count as zeros in
  the RAM CRC-32, in the recorder and in replay.

## Consequences

- Every CPU access to a registered buffer costs a trap while recording
  (a few hundred cycles, ADR 0003; about 350 instructions on QEMU), and
  every load is a 16-byte log entry. A buffer the program reads byte by byte is costly;
  the program can copy it out once (an LDM per eight words) and work on
  the copy.
- A buffer the program forgets to register replays wrong. Replay usually
  notices (a later peripheral load or the end checksum differs) but
  cannot say why; `docs/HARDWARE_VERIFICATION.md` and the CubeIDE guide
  say to register every DMA destination.
- Buffers the DMA only reads (transmit buffers) need no registration.
- Buffers must fit the MPU's rules; `BS_DMA_BUFFER(size)` gives the
  alignment, and `bs_record_dma_buffer()` refuses anything else.

## How it is tested

- `recorder/tests/test_thumb_ldst.c`: assembler vectors for every new
  form, and the robustness sweep over the multiple and dual spaces.
- `mmio_trap_test.c` (QEMU): each new form on a trapped RAM window
  against the same code untrapped: registers, writeback, memory, and one
  log entry per word inside the window, in order; also from below the
  window into it.
- `scripts/replay-dma-test.py` (QEMU): QEMU's mps2-an386 has no DMA
  controller, so the script plays one through QEMU's GDB stub, writing
  the buffer at random moments while the program runs. 10 runs replay
  exactly; changing any recorded DMA load makes replay fail; without the
  DMAR chunk the recording does not replay.
- `record_dma_hw.c` with `scripts/hil/m7_dma_nucleo_f411re.py`: real DMA2
  memory-to-memory transfers on the NUCLEO-F411RE (pending on the board;
  CI runs it on QEMU's netduinoplus2, which has no DMA model, for the
  recording path).
