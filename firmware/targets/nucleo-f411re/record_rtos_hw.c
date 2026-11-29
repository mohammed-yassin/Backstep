/*
 * M8 hardware test: FreeRTOS on the NUCLEO-F411RE, 20 recordings made
 * from inside a task, replayed on the PC.
 *
 * The demo of firmware/targets/qemu-mps2-an386/rtos_demo.c on the board:
 *   producer  (priority 2)  reads TIM2's free-running counter, sends it to
 *                           q_raw, sleeps one or two ticks
 *   consumer  (priority 2)  q_raw -> floating-point work -> q_cooked
 *   logger    (priority 1)  q_cooked -> folds into g_hash
 *   monitor   (priority 3)  records RUNS runs of ITEMS logged items each;
 *                           takes TIM3's interrupt events from q_isr
 * TIM3's update interrupt (priority 0x80, through BS_IRQ_STUB) sends to
 * q_isr with xQueueSendFromISR and yields; the 1 kHz tick (SysTick, also
 * through a stub) preempts and time-slices. The idle task counts its
 * rounds and sleeps (WFI).
 *
 * After each run the monitor stops the scheduler, sends the recording over
 * USART2 as in the M4 test (BSREC RUN <n>, BSREC BEGIN, hex, BSREC END)
 * and lets the tasks go on. scripts/hil/m8_nucleo_f411re.py replays all.
 * CI runs the image on QEMU's netduinoplus2 (scripts/qemu-nucleo-irq-smoke.py
 * --rtos).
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
#include "nucleo_test.h"
#include "vectors.h"

#define RUNS 20u
#define ITEMS 30u

#define NVIC_ISER0 NT_REG32(0xE000E100u)
#define NVIC_IPR(n) (*(volatile uint8_t *)(0xE000E400u + (n)))
#define TIM2 0x40000000u
#define TIM3 0x40000400u
#define T_CR1 0x00u
#define T_DIER 0x0Cu
#define T_SR 0x10u
#define T_EGR 0x14u
#define T_CNT 0x24u
#define T_PSC 0x28u
#define T_ARR 0x2Cu
#define TIM(base, reg) NT_REG32((base) + (reg))
#define TIM3_IRQ 29u

extern uint32_t _sdata, _ebss, _estack, __backstep_image_start, __backstep_image_end;

static QueueHandle_t q_raw, q_cooked, q_isr;
static uint32_t g_hash = 0x811C9DC5u;
static volatile uint32_t g_logged, g_isr_count, g_isr_seen, g_idle_rounds;
static uint32_t g_run;

static struct bs_mmio_event g_log[768] BS_STATE;
static struct bs_irq_event g_irqs[256] BS_STATE;
static uint8_t g_ram[30 * 1024] BS_STATE;

__attribute__((naked)) void MemManage_Handler(void)
{
    __asm__ volatile("b bs_memmanage_handler");
}

__attribute__((naked)) void HardFault_Handler(void)
{
    __asm__ volatile("b bs_hardfault_handler");
}

void xPortSysTickHandler(void);
BS_IRQ_STUB(SysTick_Handler, xPortSysTickHandler)

void tim3_isr(void);
void tim3_stub(void);

void tim3_isr(void)
{
    BaseType_t woken = pdFALSE;
    uint32_t n = ++g_isr_count;
    TIM(TIM3, T_SR) = 0u;
    (void)xQueueSendFromISR(q_isr, &n, &woken);
    portYIELD_FROM_ISR(woken);
}

BS_IRQ_STUB(tim3_stub, tim3_isr)

__attribute__((section(".isr_vector.device"), used))
const void *const g_device_vectors[TIM3_IRQ + 1u] = {
    [TIM3_IRQ] = (const void *)tim3_stub,
};

void vApplicationIdleHook(void)
{
    uint32_t n = g_idle_rounds + 1u;
    g_idle_rounds = n;
    __asm__ volatile("wfi" ::"r"(n) : "memory");
}

static void fold(uint32_t v)
{
    g_hash = (g_hash ^ v) * 0x01000193u;
}

static void producer(void *arg)
{
    (void)arg;
    for (;;) {
        uint32_t v = TIM(TIM2, T_CNT);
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
            for (i = 0; i < 400u + (v & 255u); ++i) {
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

static void dump_hex(const void *data, uint32_t len, void *ctx)
{
    static const char hex[] = "0123456789ABCDEF";
    uint32_t *column = (uint32_t *)ctx;
    const uint8_t *p = (const uint8_t *)data;
    uint32_t i;
    for (i = 0; i < len; ++i) {
        test_putc(hex[p[i] >> 4]);
        test_putc(hex[p[i] & 0xFu]);
        if (++*column == 32u) {
            test_putc('\n');
            *column = 0u;
        }
    }
}

static void crc_piece(const void *data, uint32_t len, void *ctx)
{
    uint32_t *crc = (uint32_t *)ctx;
    *crc = bs_crc32_update(*crc, data, len);
}

static uint32_t send_recording(void)
{
    uint32_t crc = 0u, column = 0u, bytes = bs_record_write(crc_piece, &crc);
    test_puts("BSREC RUN ");
    test_put_u32(g_run);
    test_puts("\n");
    if (bytes == 0u) {
        test_puts("BSREC NONE loads ");
        test_put_u32(bs_mmio_trap_stats()->loads);
        test_puts(" dropped ");
        test_put_u32(bs_mmio_trap_stats()->dropped);
        test_puts(" interrupts ");
        test_put_u32(bs_irq_record_count());
        test_puts("\n");
        return 0u;
    }
    test_puts("BSREC BEGIN ");
    test_put_u32(bytes);
    test_puts("\n");
    (void)bs_record_write(dump_hex, &column);
    if (column != 0u) {
        test_putc('\n');
    }
    test_puts("BSREC END ");
    test_put_hex(crc);
    test_puts("\n");
    return bytes;
}

static void monitor(void *arg)
{
    struct bs_record_config cfg;
    uint32_t n, complete = 0u;
    (void)arg;

    cfg.target_id = BS_TARGET_NUCLEO_F411RE;
    cfg.image_start = &__backstep_image_start;
    cfg.image_end = &__backstep_image_end;
    cfg.ram_start = &_sdata;
    cfg.ram_end = &_ebss; /* task stacks and queues: the heap, in .bss */
    cfg.stack_top = &_estack;
    cfg.stack_bottom = (const void *)((uintptr_t)&_estack - 2048u); /* the main stack */
    cfg.log = g_log;
    cfg.log_capacity = sizeof g_log / sizeof g_log[0];
    cfg.ram_buffer = g_ram;
    cfg.ram_buffer_capacity = sizeof g_ram;
    cfg.irq_log = g_irqs;
    cfg.irq_capacity = sizeof g_irqs / sizeof g_irqs[0];

    for (g_run = 1u; g_run <= RUNS; ++g_run) {
        uint32_t target = g_logged + ITEMS;
        if (bs_record_begin(&cfg) != 0) {
            test_check(0, "MPU present");
            test_finish();
        }
        /* ---- recorded (all tasks, the tick and the interrupt) ---- */
        while (g_logged < target) {
            if (xQueueReceive(q_isr, &n, 2) == pdTRUE) {
                g_isr_seen += n;
            }
        }
        fold(g_isr_seen);
        bs_record_end();
        /* ---- not recorded ---- */
        vTaskSuspendAll();
        complete += send_recording() != 0u;
        (void)xTaskResumeAll();
    }
    vTaskSuspendAll();
    test_puts("rtos: interrupts ");
    test_put_u32(g_isr_count);
    test_puts("\n");
    test_check(complete == RUNS, "20 recordings complete");
    test_check(g_isr_count > 0u, "the TIM3 interrupt ran");
    test_finish();
    for (;;) {
    }
}

int main(void)
{
    test_uart_init();
    NT_RCC_APB1ENR |= (1u << 0) | (1u << 1); /* TIM2, TIM3 */
    (void)NT_RCC_APB1ENR;
    TIM(TIM2, T_PSC) = 0u;
    TIM(TIM2, T_ARR) = 0xFFFFFFFFu;
    TIM(TIM2, T_EGR) = 1u;
    TIM(TIM2, T_CR1) = 1u;
    TIM(TIM3, T_PSC) = 15u;   /* 1 MHz */
    TIM(TIM3, T_ARR) = 3999u; /* an update every 4 ms */
    TIM(TIM3, T_EGR) = 1u;
    TIM(TIM3, T_SR) = 0u;
    TIM(TIM3, T_DIER) = 1u;
    TIM(TIM3, T_CR1) = 1u;
    NVIC_IPR(TIM3_IRQ) = 0x80u;
    NVIC_ISER0 = 1u << TIM3_IRQ;
    test_puts("BACKSTEP-M8 NUCLEO-F411RE FreeRTOS record and replay test\n");

    q_raw = xQueueCreate(4, sizeof(uint32_t));
    q_cooked = xQueueCreate(4, sizeof(uint32_t));
    q_isr = xQueueCreate(8, sizeof(uint32_t));
    (void)xTaskCreate(producer, "producer", 256, 0, 2, 0);
    (void)xTaskCreate(consumer, "consumer", 256, 0, 2, 0);
    (void)xTaskCreate(logger, "logger", 256, 0, 1, 0);
    (void)xTaskCreate(monitor, "monitor", 768, 0, 3, 0);
    vTaskStartScheduler();
    test_check(0, "scheduler started");
    test_finish();
    return 0;
}
