# Backstep with FreeRTOS

Firmware that runs FreeRTOS records and replays like any other: the
recording can start and end inside a task, and replay reproduces every
task switch, the tick and every interrupt. In GDB the tasks are threads,
and `backstep why` names the task that wrote a variable. The design is in
[ADR 0015](adr/0015-freertos.md).

## Setup

With the Cortex-M4F port (`portable/GCC/ARM_CM4F`, what STM32CubeIDE
uses for an STM32F4):

1. **Interrupts through stubs.** As without an RTOS, each interrupt that
   may arrive while recording enters through a recording stub
   ([`backstep_irq.h`](../recorder/include/backstep_irq.h)). That
   includes the kernel's tick:

   ```c
   void xPortSysTickHandler(void);
   BS_IRQ_STUB(SysTick_Handler, xPortSysTickHandler)
   BS_IRQ_STUB(tim3_stub, tim3_isr)   /* and point TIM3's vector at tim3_stub */
   ```

   PendSV and SVC keep the kernel's handlers
   (`#define xPortPendSVHandler PendSV_Handler` and
   `#define vPortSVCHandler SVC_Handler` in `FreeRTOSConfig.h`, as usual).
   Replay reproduces them itself. In an STM32CubeIDE project,
   `backstep_cube.h` already sends SysTick and every interrupt through a
   stub before the generated handler ([docs/CUBEIDE.md](CUBEIDE.md)); that
   combination with CubeMX's FreeRTOS middleware is not tested yet.
2. **Record from a task** (or from `main` before the scheduler starts).
   `bs_record_begin()` and `bs_record_end()` work on a task's stack. That
   task's stack needs **1 KB free** below the point of the call: the
   snapshot code runs there.
3. **The heap is in the recording** when it is a static array in `.bss`
   (heap_1 to heap_4, which is where task stacks and queues live). Give
   `cfg.ram_end = &_ebss` as usual, and size `ram_buffer` for it.
4. **An idle hook that counts.** If the idle task sleeps (`WFI`) or spins,
   let it change something each round:

   ```c
   static volatile uint32_t g_idle_rounds;
   void vApplicationIdleHook(void)
   {
       uint32_t n = g_idle_rounds + 1u;
       g_idle_rounds = n;
       __asm__ volatile("wfi" ::"r"(n) : "memory");
   }
   ```

   Without it, every round of the idle loop looks the same. Replay then
   places an interrupt that arrived there in the first round. That
   reaches the same end state, but possibly earlier than on the chip
   (ADR 0015).

`configUSE_TRACE_FACILITY 1` gives GDB small thread numbers.

## Debugging

```console
$ backstep gdb firmware.elf recording.bsr
(gdb) info threads            # the tasks, with their states
(gdb) thread 3                # a waiting task: its registers and stack
(gdb) bt
```

`backstep why` attributes each access to the task that made it, and finds
lost updates between tasks:

```console
$ backstep why rtos_race.elf recording.bsr g_events
lost update: a write based on a stale read
  read:
  position    820933  read  by task counter A
                      0x00000096 in add_event at rtos_race.c:65
  overwritten writes of another context:
  position    821788  write by task counter B
  ...
```

The example is `firmware/targets/qemu-mps2-an386/rtos_race.c`: two tasks
add to a counter without a lock, and the tick switches between them.

## Tested

- `scripts/replay-rtos-test.py`: 20 of 20 QEMU runs replay exactly, and
  QEMU's own trace of the recorded stretch equals the replay state for
  state.
- `scripts/gdb-rtos-test.py`: threads and their registers.
- `scripts/why-test.py --rtos-race`: the race.
- On the NUCLEO-F411RE: `scripts/hil/m8_nucleo_f411re.py` (20 of 20 runs),
  queued in [HARDWARE_VERIFICATION.md](HARDWARE_VERIFICATION.md).
