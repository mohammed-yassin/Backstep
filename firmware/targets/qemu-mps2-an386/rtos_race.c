/*
 * Example bug for `backstep why` under FreeRTOS (M8): two tasks count
 * events in one variable without a lock.
 *
 * Two tasks of the same priority, time-sliced by the tick, each add to
 * g_events with a read, some work and a write. When the tick switches
 * tasks between one task's read and its write, the other task's
 * additions are overwritten when the first resumes: a lost update. The
 * monitor task compares g_events with the tasks' own counts and ends the
 * recording when events are missing.
 *
 *   $ backstep why rtos_race.elf recording.bsr g_events
 *   -> lost update: read in one task at RTOS-RACE-READ, the other task's
 *      writes (RTOS-RACE-STORE), overwritten by the first task's stale
 *      store (RTOS-RACE-STORE)
 *
 * SPDX-License-Identifier: MIT
 */
#include <stdint.h>

#include "FreeRTOS.h"
#include "task.h"

#include "backstep.h"
#include "backstep_irq.h"
#include "backstep_record.h"
#include "qemu_test.h"
#include "vectors.h"

extern uint32_t _sdata, _ebss, _estack, __backstep_image_start, __backstep_image_end;

static volatile uint32_t g_events;       /* shared: the bug */
static volatile uint32_t g_counted[2];   /* each task's own count */
static volatile uint32_t g_work;
static volatile uint32_t g_idle_rounds;

static struct bs_mmio_event g_log[1024] BS_STATE;
static struct bs_irq_event g_irqs[2048] BS_STATE;
static uint8_t g_ram[65536] BS_STATE;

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

void vApplicationIdleHook(void)
{
    uint32_t n = g_idle_rounds + 1u;
    g_idle_rounds = n;
    __asm__ volatile("wfi" ::"r"(n) : "memory");
}

static void __attribute__((noinline)) add_event(uint32_t who)
{
    uint32_t i, v = g_events; /* RTOS-RACE-READ */
    for (i = 0; i < 40u; ++i) { /* work between the read and the write */
        g_work = g_work * 33u + i;
    }
    g_events = v + 1u; /* RTOS-RACE-STORE */
    g_counted[who]++;
}

static void counter(void *arg)
{
    uint32_t who = (uint32_t)(uintptr_t)arg, i;
    for (;;) {
        add_event(who);
        for (i = 0; i < 25u; ++i) { /* other work, where a switch is harmless */
            g_work ^= i;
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

static void monitor(void *arg)
{
    static const char k_name[] = "recording.bsr";
    struct bs_record_config cfg;
    uint32_t bytes, round;
    int shown = 0;
    (void)arg;

    cfg.target_id = BS_TARGET_QEMU_MPS2_AN386;
    cfg.image_start = &__backstep_image_start;
    cfg.image_end = &__backstep_image_end;
    cfg.ram_start = &_sdata;
    cfg.ram_end = &_ebss;
    cfg.stack_top = &_estack;
    cfg.stack_bottom = (const void *)((uintptr_t)&_estack - 8192u);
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
    /* ---- recorded ---- */
    for (round = 0; round < 400u; ++round) {
        vTaskDelay(1);
        /* Fewer events than counted: some were lost. (One more, briefly,
         * is a task between its store and its own count.) */
        if (g_events < g_counted[0] + g_counted[1]) {
            shown = 1;
            break;
        }
    }
    bs_record_end();
    /* ---- not recorded ---- */
    vTaskSuspendAll();
    g_handle = semihost_open_write(k_name, sizeof k_name - 1u);
    bytes = bs_record_write(put, 0);
    semihost_close(g_handle);
    test_check(bytes != 0u && g_write_ok != 0u, "recording.bsr written");
    test_check(shown, "the bug showed");
    test_puts(shown ? "rtos race: events were lost; recording written\n" : "rtos race: no lost event\n");
    test_finish();
}

int main(void)
{
    test_uart_init();
    test_puts("Backstep M8 FreeRTOS race demo\n");
    (void)xTaskCreate(counter, "counter A", 512, (void *)0, 1, 0);
    (void)xTaskCreate(counter, "counter B", 512, (void *)1, 1, 0);
    (void)xTaskCreate(monitor, "monitor", 1024, 0, 2, 0);
    vTaskStartScheduler();
    test_check(0, "scheduler started");
    test_finish();
    return 0;
}
