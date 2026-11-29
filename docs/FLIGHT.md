# The flight recorder

The flight recorder records all the time, in a fixed amount of RAM, and
keeps the last stretch that fits. When something goes wrong (a fault, a
failed assertion, a watchdog reset), that stretch can be replayed and
debugged on the PC, backwards and forwards, like any other recording. The
design is in [ADR 0016](adr/0016-flight-recorder.md).

## How it works

- **Checkpoints.** The program calls `bs_flight_checkpoint()` now and
  then, for example once per main-loop round or from a low-priority task.
  Each checkpoint takes a snapshot of the RAM, packed so that zero
  stretches and fill patterns take a word or two, into a ring called the
  store.
- **Rings of events.** Peripheral loads and interrupts are recorded as
  usual, but into two rings.
- **Segments.** A snapshot and the events after it form a segment. When a
  ring has no room left, the oldest segment is dropped.
- **The recording** is the oldest snapshot kept and every event since: an
  ordinary recording, which `backstep replay`, `gdb`, `why` and `timeline`
  read.

## Setup

1. **The recorder's setup.** Do the usual setup first: the MPU-trap
   handlers, interrupts through stubs (`backstep_irq.h`), and a
   `.backstep` section. In an STM32CubeIDE project that is
   [CUBEIDE.md](CUBEIDE.md).
2. **A section that survives a reset.** Put this in the linker script,
   after `.backstep`:

   ```text
   .noinit_backstep (NOLOAD) : { . = ALIGN(4); *(.noinit_backstep*) . = ALIGN(4); } > RAM
   ```

   The start-up code must not clear it. Unlike `.backstep`, it is not
   cleared by `backstep_cube.h` either.
3. **The rings.** Each ring is a power of two of events, and the store is
   words. All three go in `BS_NOINIT` memory:

   ```c
   #include "backstep_flight.h"

   static struct bs_mmio_event g_mmio_ring[512] BS_NOINIT;  /* 8 KB */
   static struct bs_irq_event g_irq_ring[128] BS_NOINIT;    /* 10.5 KB */
   static uint32_t g_store[4096] BS_NOINIT;                 /* 16 KB */
   ```

4. **Start, checkpoint, stop.**

   ```c
   struct bs_flight_config cfg = {
       .target_id = BS_TARGET_NUCLEO_F411RE,
       .image_start = &__backstep_image_start, .image_end = &__backstep_image_end,
       .ram_start = &_sdata, .ram_end = &_ebss,
       .stack_bottom = stack_bottom, .stack_top = &_estack,
       .mmio_ring = g_mmio_ring, .mmio_ring_count = 512,
       .irq_ring = g_irq_ring, .irq_ring_count = 128,
       .store = g_store, .store_words = 4096,
   };

   int main(void)
   {
       ...
       if (bs_flight_saved()) {            /* a recording from before the reset */
           bs_flight_write(send, ctx);     /* over a UART, into flash... */
           bs_flight_discard();
       }
       bs_flight_start(&cfg);
       for (;;) {
           work();
           bs_flight_checkpoint();
       }
   }

   void assert_failed(...)            { bs_flight_stop(); NVIC_SystemReset(); }
   void bs_mmio_trap_fatal(uint32_t pc, uint32_t reason)
                                      { bs_flight_stop(); NVIC_SystemReset(); }
   ```

   `bs_flight_stop()` ends the recording with its end state. After the
   restart the recording is checked and written. A reset that comes with
   no stop (a watchdog, the reset pin) does not lose it either: after the
   restart `bs_flight_saved()` finds where the events end. That recording
   has an **open end**: replay runs it up to where the program needed a
   peripheral load that was not recorded, or asked for the reset, but
   checks no end state.

`backstep import` turns what the board sent over its serial port into a
file, as for any recording.

## Choosing the sizes

- **The history** is between one and sixteen segments, the newest of them
  possibly partial. A segment must fit in the rings on its own. If its
  loads or interrupts overflow a ring, it is lost, the history restarts at
  the next checkpoint, and `bs_flight_status()->overflows` counts it.
  Checkpoint more often, or give the rings more room.
- **The store** must hold at least one packed snapshot. A snapshot covers
  `[ram_start, ram_end)` and the stack area. The last snapshot's size,
  before and after packing, is in `bs_flight_status()`.
- **A checkpoint** runs with interrupts masked, for about 8 instructions
  per byte of RAM. For 8.6 KB that is about 70,000 instructions: 0.7 ms
  at 100 MHz and one instruction per cycle. Call it where that pause does
  no harm.
- **The RAM budget**: `scripts/ram-budget.py firmware.map --budget N`
  reads the sizes of `.backstep` and `.noinit_backstep` from the linker
  map and fails above `N` bytes. `--elf` names the largest objects.

## Rules

- Call `bs_flight_checkpoint()` from thread mode: a task, or the main
  loop. From an interrupt handler it does nothing. It needs 1280 bytes of
  free stack below the caller (`BS_FLIGHT_SCRATCH_BYTES`): give a FreeRTOS
  task that much more.
- The program must not read the recorder's state while recording, not
  even `bs_flight_status()`: in replay that memory reads as zeros.
- DMA buffers (`bs_record_dma_buffer()`) are not supported with the flight
  recorder yet: `bs_flight_start()` refuses them.

## Tested

- `scripts/replay-flight-test.py`, on QEMU:
  - runs whose history wrapped many times, crashes, resets and watchdog
    resets all replay exactly; damaged recordings are refused;
  - QEMU's instruction trace equals the replay from a late checkpoint;
  - FreeRTOS, with checkpoints taken from a task;
  - the RAM budget and the costs: 261 instructions per trapped load,
    8 per byte of RAM per checkpoint.
- `scripts/hil/m9_nucleo_f411re.py`: on the NUCLEO-F411RE, a stopped
  recording across a software reset, and one cut short by the independent
  watchdog. Queued in [HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md);
  CI runs the same image on QEMU.
