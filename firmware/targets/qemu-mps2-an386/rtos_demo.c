/*
 * FreeRTOS demo (M8) for QEMU mps2-an386: four tasks, queues and an
 * interrupt, recorded from inside a task and replayed exactly.
 *
 *   producer  (priority 2)  reads timer 1 (a trapped peripheral load),
 *                           sends it to q_raw, sleeps one or two ticks
 *   consumer  (priority 2)  q_raw -> some floating-point work -> q_cooked
 *   logger    (priority 1)  q_cooked -> folds into g_hash
 *   monitor   (priority 3)  starts the recording, takes the timer 0
 *                           interrupt's events from q_isr, ends the
 *                           recording after ITEMS logged items
 *
 * Timer 0's interrupt (priority 0x80, through BS_IRQ_STUB) sends its
 * count to q_isr with xQueueSendFromISR and yields; the kernel's tick
 * (SysTick, also through a stub) preempts and time-slices the tasks.
 * Context switches (PendSV) and SVC are reproduced by replay itself.
 *
 * The idle task sleeps (WFI) in vApplicationIdleHook.
 *
 * Semihosting argument "s=<n>" varies timer 0's period. The recording is
 * written to recording.bsr. scripts/replay-rtos-test.py runs it.
 *
 * Built with BS_TEST_FLIGHT (rtos_demo_flight.elf, M9), the monitor runs
 * the flight recorder instead: it starts it, takes a checkpoint from its
 * own task every 8 events from the interrupt, and stops it after
 * FLIGHT_ITEMS items. The rings are small, so the recording written is the
 * last stretch (scripts/replay-flight-test.py --rtos-elf).
 *
 * SPDX-License-Identifier: MIT
 */
#include <stdint.h>

#include "FreeRTOS.h"
#include "queue.h"
#include "task.h"

#include "backstep.h"
#include "backstep_irq.h"
#include "backstep_record.h"
#ifdef BS_TEST_FLIGHT
#include "backstep_flight.h"
#endif
#include "qemu_test.h"
#include "vectors.h"

#define REG32(a) (*(volatile uint32_t *)(a))
#define NVIC_ISER0 0xE000E100u
#define NVIC_IPR(n) (*(volatile uint8_t *)(0xE000E400u + (n)))
#define TIMER0 0x40000000u
#define TIMER1 0x40001000u
#define T_CTRL 0x00u
#define T_VALUE 0x04u
#define T_RELOAD 0x08u
#define T_INTCLEAR 0x0Cu
#define TIMER0_IRQ 8u

#define ITEMS 60u

extern uint32_t _sdata, _ebss, _estack, __backstep_image_start, __backstep_image_end;

static QueueHandle_t q_raw, q_cooked, q_isr;
static uint32_t g_hash = 0x811C9DC5u;
static volatile uint32_t g_logged, g_isr_count, g_isr_seen;
static uint32_t g_seed;

#ifdef BS_TEST_FLIGHT
#define FLIGHT_ITEMS 400u
static struct bs_mmio_event g_mmio_ring[512] BS_NOINIT;
static struct bs_irq_event g_irq_ring[256] BS_NOINIT;
static uint32_t g_store[8192] BS_NOINIT;
#else
static struct bs_mmio_event g_log[4096] BS_STATE;
static struct bs_irq_event g_irqs[2048] BS_STATE;
static uint8_t g_ram[65536] BS_STATE;
#endif

void MemManage_Handler(void) __attribute__((naked));
void MemManage_Handler(void)
{
    __asm__ volatile("b bs_memmanage_handler");
}

void HardFault_Handler(void) __attribute__((naked));
void HardFault_Handler(void)
{
    __asm__ volatile("b bs_hardfault_handler");
}

void xPortSysTickHandler(void);
BS_IRQ_STUB(SysTick_Handler, xPortSysTickHandler)

void timer_isr(void);
void timer_stub(void);

void timer_isr(void)
{
    BaseType_t woken = pdFALSE;
    uint32_t n = ++g_isr_count;
    REG32(TIMER0 + T_INTCLEAR) = 1u;
    (void)xQueueSendFromISR(q_isr, &n, &woken);
    portYIELD_FROM_ISR(woken);
}

BS_IRQ_STUB(timer_stub, timer_isr)

__attribute__((section(".isr_vector.device"), used))
const void *const g_device_vectors[TIMER0_IRQ + 1u] = {
    [TIMER0_IRQ] = (const void *)timer_stub,
};

/* The idle task counts its rounds and sleeps until the next interrupt, as
 * many applications do: then QEMU, with -icount sleep=off, skips the idle
 * time instead of running the idle loop (traces stay small and runs
 * deterministic). The count matters to replay: a loop that changes
 * nothing looks the same in every round, so an interrupt there could be
 * placed in any of them (docs/adr/0015-freertos.md). */
static volatile uint32_t g_idle_rounds;

void vApplicationIdleHook(void)
{
    uint32_t n = g_idle_rounds + 1u;
    g_idle_rounds = n;
    __asm__ volatile("wfi" ::"r"(n) : "memory"); /* n stays in a register */
}

static void fold(uint32_t v)
{
    g_hash = (g_hash ^ v) * 0x01000193u;
}

static void producer(void *arg)
{
    (void)arg;
    for (;;) {
        uint32_t v = REG32(TIMER1 + T_VALUE);
        (void)xQueueSend(q_raw, &v, portMAX_DELAY);
        vTaskDelay(1u + (v & 1u));
    }
}

static void consumer(void *arg)
{
    uint32_t v;
    float acc = 1.0f;
    (void)arg;
    for (;;) {
        if (xQueueReceive(q_raw, &v, portMAX_DELAY) == pdTRUE) {
            uint32_t i;
            for (i = 0; i < 400u + (v & 255u); ++i) { /* long enough to be interrupted */
                acc = acc * 0.875f + (float)((v + i) & 0xFFFFu) * 0.125f;
            }
            v ^= (uint32_t)(int32_t)acc;
            (void)xQueueSend(q_cooked, &v, portMAX_DELAY);
        }
    }
}

static void logger(void *arg)
{
    uint32_t v;
    (void)arg;
    for (;;) {
        if (xQueueReceive(q_cooked, &v, portMAX_DELAY) == pdTRUE) {
            uint32_t i;
            for (i = 0; i < 200u; ++i) {
                fold(v + i);
            }
            g_logged++;
        }
    }
}

static uint32_t g_handle;
static uint32_t g_write_ok = 1u;

static void put(const void *data, uint32_t len, void *ctx)
{
    (void)ctx;
    g_write_ok &= semihost_write(g_handle, data, len) == 0;
}

#ifdef BS_TEST_FLIGHT
static void monitor(void *arg)
{
    static const char k_name[] = "recording.bsr";
    struct bs_flight_config cfg;
    const struct bs_flight_status *st;
    uint32_t n, bytes, events = 0u;
    (void)arg;

    cfg.target_id = BS_TARGET_QEMU_MPS2_AN386;
    cfg.image_start = &__backstep_image_start;
    cfg.image_end = &__backstep_image_end;
    cfg.ram_start = &_sdata;
    cfg.ram_end = &_ebss;
    cfg.stack_top = &_estack;
    cfg.stack_bottom = (const void *)((uintptr_t)&_estack - 8192u);
    cfg.mmio_ring = g_mmio_ring;
    cfg.mmio_ring_count = sizeof g_mmio_ring / sizeof g_mmio_ring[0];
    cfg.irq_ring = g_irq_ring;
    cfg.irq_ring_count = sizeof g_irq_ring / sizeof g_irq_ring[0];
    cfg.store = g_store;
    cfg.store_words = sizeof g_store / sizeof g_store[0];
    if (bs_flight_start(&cfg) != 0) {
        test_check(0, "flight recorder started");
        test_finish();
    }
    /* ---- recorded, the last stretch kept ---- */
    while (g_logged < FLIGHT_ITEMS) {
        if (xQueueReceive(q_isr, &n, 2) == pdTRUE) {
            g_isr_seen += n;
            if ((++events & 7u) == 0u) {
                bs_flight_checkpoint(); /* from this task, on its stack */
            }
        }
    }
    fold(g_isr_seen);
    bs_flight_stop();
    /* ---- not recorded ---- */
    vTaskSuspendAll();
    REG32(TIMER0 + T_CTRL) = 0u;
    g_handle = semihost_open_write(k_name, sizeof k_name - 1u);
    bytes = bs_flight_write(put, 0);
    semihost_close(g_handle);
    st = bs_flight_status();
    test_puts("flight: checkpoints ");
    test_put_u32(st->checkpoints);
    test_puts(" segments ");
    test_put_u32(st->segments);
    test_puts(" evicted ");
    test_put_u32(st->evicted);
    test_puts(" overflows ");
    test_put_u32(st->overflows);
    test_puts(" failed ");
    test_put_u32(st->failed_snapshots);
    test_puts(" snapshot ");
    test_put_u32(st->last_raw_bytes);
    test_puts(" packed ");
    test_put_u32(st->last_packed_bytes);
    test_puts(" loads ");
    test_put_u32(st->loads);
    test_puts(" interrupts ");
    test_put_u32(st->interrupts);
    test_puts("\n");
    test_check(bytes != 0u && g_write_ok != 0u, "recording.bsr written");
    test_check(g_isr_count > 0u, "the interrupt ran");
    test_finish();
}
#else
static void monitor(void *arg)
{
    static const char k_name[] = "recording.bsr";
    struct bs_record_config cfg;
    uint32_t n, bytes;
    (void)arg;

    cfg.target_id = BS_TARGET_QEMU_MPS2_AN386;
    cfg.image_start = &__backstep_image_start;
    cfg.image_end = &__backstep_image_end;
    cfg.ram_start = &_sdata;
    cfg.ram_end = &_ebss; /* the task stacks and queues are in the heap, in .bss */
    cfg.stack_top = &_estack;
    cfg.stack_bottom = (const void *)((uintptr_t)&_estack - 8192u); /* the main stack */
    cfg.log = g_log;
    cfg.log_capacity = sizeof g_log / sizeof g_log[0];
    cfg.ram_buffer = g_ram;
    cfg.ram_buffer_capacity = sizeof g_ram;
    cfg.irq_log = g_irqs;
    cfg.irq_capacity = sizeof g_irqs / sizeof g_irqs[0];

    if (bs_record_begin(&cfg) != 0) {
        test_check(0, "MPU present");
        test_finish();
    }
    /* ---- recorded (all tasks, the tick and the interrupt) ---- */
    while (g_logged < ITEMS) {
        if (xQueueReceive(q_isr, &n, 2) == pdTRUE) {
            g_isr_seen += n;
        }
    }
    fold(g_isr_seen);
    bs_record_end();
    /* ---- not recorded ---- */
    vTaskSuspendAll();
    REG32(TIMER0 + T_CTRL) = 0u;
    g_handle = semihost_open_write(k_name, sizeof k_name - 1u);
    bytes = bs_record_write(put, 0);
    semihost_close(g_handle);
    test_puts("rtos: items ");
    test_put_u32(g_logged);
    test_puts(" interrupts ");
    test_put_u32(g_isr_count);
    test_puts("\n");
    test_check(bytes != 0u && g_write_ok != 0u, "recording.bsr written");
    test_check(g_isr_count > 0u, "the interrupt ran");
    test_finish();
}
#endif

static uint32_t seed_from_cmdline(void)
{
    char cmdline[32];
    uint32_t v = 0u, i;
    if (semihost_get_cmdline(cmdline, sizeof cmdline) != 0 || cmdline[0] != 's' || cmdline[1] != '=') {
        return 1u;
    }
    for (i = 2; cmdline[i] >= '0' && cmdline[i] <= '9'; ++i) {
        v = v * 10u + (uint32_t)(cmdline[i] - '0');
    }
    return v;
}

int main(void)
{
    test_uart_init();
    g_seed = seed_from_cmdline();
    test_puts("Backstep M8 FreeRTOS demo\n");
    REG32(TIMER1 + T_RELOAD) = 0xFFFFFFFFu;
    REG32(TIMER1 + T_CTRL) = 1u; /* free running */
    NVIC_IPR(TIMER0_IRQ) = 0x80u;
    REG32(TIMER0 + T_RELOAD) = 9000u + 1777u * (g_seed % 16u);
    REG32(TIMER0 + T_CTRL) = 1u | (1u << 3); /* enable, interrupt */
    REG32(NVIC_ISER0) = 1u << TIMER0_IRQ;

    q_raw = xQueueCreate(4, sizeof(uint32_t));
    q_cooked = xQueueCreate(4, sizeof(uint32_t));
    q_isr = xQueueCreate(8, sizeof(uint32_t));
    (void)xTaskCreate(producer, "producer", 512, 0, 2, 0);
    (void)xTaskCreate(consumer, "consumer", 512, 0, 2, 0);
    (void)xTaskCreate(logger, "logger", 512, 0, 1, 0);
    (void)xTaskCreate(monitor, "monitor", 1024, 0, 3, 0);
    vTaskStartScheduler();
    test_check(0, "scheduler started");
    test_finish();
    return 0;
}
