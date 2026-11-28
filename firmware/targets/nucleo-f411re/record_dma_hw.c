/*
 * M7 hardware test: recording firmware whose buffer a DMA controller
 * writes, on the NUCLEO-F411RE, replayed on the PC.
 *
 * Each of RUNS runs records ROUNDS transfers by DMA2 stream 0 in
 * memory-to-memory mode: 32 words read from TIM1's free-running counter
 * (so every word differs, and differs from run to run) into the DMA
 * buffer g_dma, which the program registers with bs_record_dma_buffer().
 * While a transfer runs, the main code reads the buffer (it sees the
 * transfer in progress), then waits for the transfer-complete flag and
 * reads the whole buffer with LDR, LDRB, LDRH, LDM and LDRD. SysTick
 * interrupts (through BS_IRQ_STUB) read the buffer too. Nothing the
 * emulator could compute: replay must take every one of those loads from
 * the recording.
 *
 * Each run is sent over USART2 as in the M4 test:
 *
 *   BSREC RUN <n>
 *   dma transfers <done> of <ROUNDS> polls <n>
 *   BSREC BEGIN <bytes> / hex lines / BSREC END <crc>
 *
 * scripts/hil/m7_dma_nucleo_f411re.py replays every recording with
 * `backstep replay`. On QEMU's netduinoplus2 the DMA controller is not
 * modelled (its registers read as zero), so no transfer completes there;
 * scripts/qemu-nucleo-irq-smoke.py --dma still checks that the recordings
 * (with their trapped buffer loads) replay.
 *
 * SPDX-License-Identifier: MIT
 */
#include <stdint.h>

#include "backstep.h"
#include "backstep_irq.h"
#include "backstep_record.h"
#include "nucleo_test.h"
#include "vectors.h"

#define RUNS 10u
#define ROUNDS 16u
#define WORDS 32u

#define RCC_AHB1ENR NT_REG32(0x40023830u)
#define RCC_APB2ENR NT_REG32(0x40023844u)
#define TIM1_CR1 NT_REG32(0x40010000u)
#define TIM1_EGR NT_REG32(0x40010014u)
#define TIM1_CNT_ADDR 0x40010024u
#define TIM1_PSC NT_REG32(0x40010028u)
#define TIM1_ARR NT_REG32(0x4001002Cu)
#define DMA2_LISR NT_REG32(0x40026400u)
#define DMA2_LIFCR NT_REG32(0x40026408u)
#define DMA2_S0CR NT_REG32(0x40026410u)
#define DMA2_S0NDTR NT_REG32(0x40026414u)
#define DMA2_S0PAR NT_REG32(0x40026418u)
#define DMA2_S0M0AR NT_REG32(0x4002641Cu)
#define DMA2_S0FCR NT_REG32(0x40026424u)
#define STREAM0_FLAGS 0x3Du /* FEIF0, DMEIF0, TEIF0, HTIF0, TCIF0 */
#define TCIF0 (1u << 5)
#define TEIF0 (1u << 3)
#define SYST_CSR NT_REG32(0xE000E010u)
#define SYST_RVR NT_REG32(0xE000E014u)
#define SYST_CVR NT_REG32(0xE000E018u)
#define SCB_SHPR3 NT_REG32(0xE000ED20u)
#define SCB_ICSR NT_REG32(0xE000ED04u)

extern uint32_t _sdata, _ebss, _estack, __backstep_image_start, __backstep_image_end;

/* The DMA buffer: two halves of WORDS words, aligned to its size. */
static volatile uint32_t g_dma[2u * WORDS] BS_DMA_BUFFER(256);

static uint32_t g_hash = 0x811C9DC5u;
static volatile uint32_t g_isr_hash;
static volatile uint32_t g_ticks;
static uint32_t g_run, g_done, g_polls;

static struct bs_mmio_event g_log[4096] BS_STATE;
static struct bs_irq_event g_irqs[512] BS_STATE;
static uint8_t g_ram[8192] BS_STATE;

__attribute__((naked)) void MemManage_Handler(void)
{
    __asm__ volatile("b bs_memmanage_handler");
}

__attribute__((naked)) void HardFault_Handler(void)
{
    __asm__ volatile("b bs_hardfault_handler");
}

void systick_isr(void);
void systick_stub(void);

void systick_isr(void)
{
    uint32_t t = g_ticks++;
    g_isr_hash = (g_isr_hash ^ g_dma[t & (2u * WORDS - 1u)]) * 0x01000193u;
}

BS_IRQ_STUB(systick_stub, systick_isr)

void SysTick_Handler(void) __attribute__((naked));
void SysTick_Handler(void)
{
    __asm__ volatile("b systick_stub");
}

static void fold(uint32_t v)
{
    g_hash = (g_hash ^ v) * 0x01000193u;
}

/* Start a transfer of WORDS counter values into half `half`. */
static void dma_start(uint32_t half)
{
    DMA2_S0CR = 0u;
    while (DMA2_S0CR & 1u) {
    }
    DMA2_LIFCR = STREAM0_FLAGS;
    DMA2_S0PAR = TIM1_CNT_ADDR;
    DMA2_S0M0AR = (uint32_t)(uintptr_t)&g_dma[half * WORDS];
    DMA2_S0NDTR = WORDS;
    DMA2_S0FCR = (1u << 2) | 3u; /* FIFO (memory-to-memory needs it), full threshold */
    DMA2_S0CR = (2u << 6)        /* memory to memory */
                | (1u << 10)     /* memory increment */
                | (2u << 11)     /* peripheral (source) words */
                | (2u << 13)     /* memory words */
                | 1u;            /* enable */
}

/* Read the buffer every way the trap emulates. */
static void __attribute__((noinline)) consume(uint32_t half)
{
    const volatile uint32_t *p = &g_dma[half * WORDS];
    uint32_t i, a, b;
    for (i = 0; i < WORDS; i += 4u) {
        fold(p[i]);
    }
    for (i = 0; i < 8u; ++i) {
        fold(((const volatile uint8_t *)p)[4u * i + 1u] +
             ((const volatile uint16_t *)p)[2u * i + 1u]);
    }
    __asm__ volatile("ldm.w %[p], {r2, r3, r12}\n\t"
                     "eor %[a], r2, r3\n\t"
                     "eor %[a], %[a], r12"
                     : [a] "=r"(a)
                     : [p] "r"(&p[8])
                     : "r2", "r3", "r12", "memory");
    fold(a);
    __asm__ volatile("ldrd %[a], %[b], [%[p], #64]" : [a] "=&r"(a), [b] "=&r"(b) : [p] "r"(p) : "memory");
    fold(a ^ (b << 1));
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
    uint32_t crc = 0u, column = 0u, bytes;
    SYST_CSR = 0u;
    SCB_ICSR = 1u << 25; /* PENDSTCLR */
    bytes = bs_record_write(crc_piece, &crc);
    test_puts("BSREC RUN ");
    test_put_u32(g_run);
    test_puts("\ndma transfers ");
    test_put_u32(g_done);
    test_puts(" of ");
    test_put_u32(ROUNDS);
    test_puts(" polls ");
    test_put_u32(g_polls);
    test_puts("\n");
    if (bytes == 0u) {
        /* Unusable: a log overflowed (or the recorder failed). */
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

int main(void)
{
    struct bs_record_config cfg;
    uint32_t round, complete = 0u;

    test_uart_init();
    RCC_AHB1ENR |= 1u << 22; /* DMA2 */
    RCC_APB2ENR |= 1u << 0;  /* TIM1 */
    (void)RCC_APB2ENR;
    TIM1_PSC = 0u;
    TIM1_ARR = 0xFFFFu;
    TIM1_EGR = 1u;
    TIM1_CR1 = 1u;
    SCB_SHPR3 = (SCB_SHPR3 & 0x00FFFFFFu) | (0x40u << 24); /* SysTick */
    test_puts("BACKSTEP-M7 NUCLEO-F411RE DMA record and replay test\n");
    test_check(bs_record_dma_buffer((const void *)g_dma, sizeof g_dma) == 0, "DMA buffer registered");

    cfg.target_id = BS_TARGET_NUCLEO_F411RE;
    cfg.image_start = &__backstep_image_start;
    cfg.image_end = &__backstep_image_end;
    cfg.ram_start = &_sdata;
    cfg.ram_end = &_ebss;
    cfg.stack_top = &_estack;
    cfg.stack_bottom = (const void *)((uintptr_t)&_estack - 4096u);
    cfg.log = g_log;
    cfg.log_capacity = sizeof g_log / sizeof g_log[0];
    cfg.ram_buffer = g_ram;
    cfg.ram_buffer_capacity = sizeof g_ram;
    cfg.irq_log = g_irqs;
    cfg.irq_capacity = sizeof g_irqs / sizeof g_irqs[0];

    for (g_run = 1u; g_run <= RUNS; ++g_run) {
        g_done = 0u;
        g_polls = 0u;
        /* Tens of interrupts per run on the board, where each trapped
         * load costs a few hundred cycles. */
        SYST_RVR = 6000u + 397u * g_run;
        SYST_CVR = 0u;
        SYST_CSR = 7u; /* processor clock, interrupt, enable */
        if (bs_record_begin(&cfg) != 0) {
            test_check(0, "MPU present");
            test_finish();
        }
        /* ---- recorded ---- */
        for (round = 0; round < ROUNDS; ++round) {
            uint32_t half = round & 1u, n = 0u, flags;
            dma_start(half);
            fold(g_dma[half * WORDS + (round % WORDS)]); /* maybe mid-transfer */
            do {
                flags = DMA2_LISR;
                n++;
            } while ((flags & (TCIF0 | TEIF0)) == 0u && n < 64u); /* a transfer takes a few polls */
            g_polls += n;
            g_done += (flags & TCIF0) != 0u;
            consume(half);
        }
        fold(g_isr_hash);
        bs_record_end();
        /* ---- not recorded ---- */
        complete += send_recording() != 0u;
    }
    test_check(complete == RUNS, "every run recorded");
    test_finish();
    return 0;
}
