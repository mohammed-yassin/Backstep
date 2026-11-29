# ADR 0015: Recording firmware that runs FreeRTOS

**Status:** Accepted (M8, parts 1 and 2)

## Context

Under an RTOS the code that is interrupted is a task running on its own
stack (PSP), and the scheduler switches tasks from PendSV, entered by
software after the tick or a FromISR call. M4's interrupt stub assumed
the main stack. The recorder assumed the recording ends on it too.

## Decision

- **The stubs find the frame on either stack.** `BS_IRQ_STUB` and
  `BS_IRQ_DISPATCH` take the interrupted context's frame from PSP when
  EXC_RETURN bit 2 says so. The stub itself still runs, and zeroes its
  scratch, on the main stack. The interrupt key (ADR 0004) is unchanged:
  the interrupted SP is then the task's SP, and the stack hash covers 128
  bytes above it.
- **The kernel's own exceptions need nothing.** PendSV and SVC are
  entered by software, which the emulator reproduces exactly, so
  `vPortSVCHandler` and `xPortPendSVHandler` stay the vector table's
  handlers. The tick and the device interrupts enter through stubs, like
  any interrupt (`BS_IRQ_STUB(SysTick_Handler, xPortSysTickHandler)`).
- **Recording from a task.** `bs_record_begin()` and `bs_record_end()`
  may be called from a task. Its stack (from the heap, in `.bss`) is in
  the recorded static RAM, so the stack area of the configuration stays
  the main stack. A task that ends the recording does it on its own stack,
  so:
  - the end checksum's second region is the main stack's live part (from
    MSP) when the end SP is outside the stack area;
  - the `BS_SNAPSHOT_SAVE_BYTES` below the end SP, where the recorder's
    final snapshot code runs, count as zeros in the end RAM checksum,
    in the recorder and in replay. The task's stack must have that much
    free below its SP (1 KB).
- **Loops that change nothing.** An idle loop that only waits (`WFI`)
  looks the same in every round. An interrupt recorded there would match
  in any round, and every choice reaches the same end state. So replay
  could not tell them apart, and would place it in the first, possibly
  not the chip's. A counter in the idle hook makes the rounds distinct.
  The demo does this.

- **GDB threads (part 2).** `backstep gdb` finds FreeRTOS from the ELF's
  DWARF (`pxCurrentTCB`, the kernel's task lists, the layouts of `TCB_t`,
  `List_t` and `ListItem_t`), so no kernel configuration is assumed.
  - It walks the lists in the replayed memory at each stop and answers
    `qfThreadInfo`, `qThreadExtraInfo` (name and state), `qC` and `T`.
  - `Hg` selects a thread for register reads. A task that is not running
    has its registers read from its stack, in the Cortex-M4F port's
    layout: r4-r11 and EXC_RETURN at `pxTopOfStack`, S16-S31 if it had an
    FP context, then the hardware frame.
  - The thread id is `uxTCBNumber` (`configUSE_TRACE_FACILITY`), or the
    TCB address without it.
  - Other ports (Cortex-M3/M0 without the FP registers) would need their
    own layout.

## Consequences

- No RTOS-specific code in the recorder or replay: FreeRTOS's port runs
  unchanged, as the kernel's own source. Other RTOSes that switch
  contexts from PendSV should work the same way.
- An interrupt in an idle loop without such a counter replays to the
  same end state, but possibly one round earlier than on the chip.

## How it is tested

`firmware/targets/qemu-mps2-an386/rtos_demo.c` runs FreeRTOS V11.1.0
(`scripts/fetch-freertos.sh`, pinned), with the Cortex-M4F port, hard
float and heap_4. It has four tasks, three queues, a timer interrupt
that sends from its handler and yields, and the 1 kHz tick. The
recording starts and ends in a task. `scripts/replay-rtos-test.py`:

- 20 of 20 runs replay exactly, with interrupts arriving in at least
  three tasks' stacks;
- QEMU's own trace of two runs equals the replay state for state,
  S0-S31 and FPSCR included (about 500,000 states each), across context
  switches and lazy FP preservation;
- re-signed corruptions of interrupts and loads are detected.

`scripts/gdb-rtos-test.py` checks the threads:
- `info threads` lists the five tasks with their states at two
  positions;
- `bt` in a blocked task's thread reaches its function;
- for every task not running, the registers its thread shows equal the
  core's when that task next resumes (r0-r12, SP, LR, PC).
