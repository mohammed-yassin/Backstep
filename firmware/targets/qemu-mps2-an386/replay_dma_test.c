/*
 * DMA replay test (M7) for QEMU mps2-an386.
 *
 * A DMA controller writes RAM behind the CPU's back, so replay cannot
 * compute what the CPU later reads there. The recorder traps the CPU's
 * accesses to registered DMA buffers (bs_record_dma_buffer) and logs the
 * loads, and replay takes them from the log.
 *
 * QEMU's mps2-an386 has no DMA controller, so scripts/replay-dma-test.py
 * plays one: it attaches to QEMU's GDB stub and, while the program runs,
 * stops it at random moments, writes new data into the buffer and lets
 * it continue. Like a DMA transfer, the writes happen between two
 * instructions and the CPU never sees them happen. The buffer:
 *
 *   word 0       sequence number, written last by the "DMA"
 *   words 1-55   data
 *   words 56-63  written by the CPU (acknowledgements, results)
 *
 * The main code polls the sequence number; each new one is processed
 * with every kind of access the trap emulates: LDR/LDRH/LDRB/LDRSB,
 * LDM (16- and 32-bit, increment after and decrement before), LDRD, and
 * the stores STR, STRH, STRB, STRD, STM, back into the buffer. A timer
 * interrupt reads the buffer too. The run ends after UPDATES new
 * sequence numbers (or POLLS polls), and the recording is written to
 * recording.bsr; `backstep replay` must reproduce it exactly.
 *
 * SPDX-License-Identifier: MIT
 */
#include <stdint.h>

#include "backstep.h"
#include "backstep_irq.h"
#include "backstep_record.h"
#include "qemu_test.h"
#include "vectors.h"

#define REG32(a) (*(volatile uint32_t *)(a))
#define NVIC_ISER0 0xE000E100u
#define NVIC_IPR(n) (*(volatile uint8_t *)(0xE000E400u + (n)))
#define TIMER0 0x40000000u
#define T_CTRL 0x00u
#define T_RELOAD 0x08u
#define T_INTCLEAR 0x0Cu
#define TIMER0_IRQ 8u

#define UPDATES 40u
#define POLLS 20000u

extern uint32_t _sdata, _ebss, _estack, __backstep_image_start, __backstep_image_end;

/* The DMA buffer: 256 bytes, aligned to its size (an MPU region). Its
 * address is printed for the "DMA" (the test script). */
static volatile uint32_t g_dma[64] BS_DMA_BUFFER(256);

static uint32_t g_hash = 0x811C9DC5u;
static volatile uint32_t g_isr_seen;
static volatile uint32_t g_isr_count;
static uint32_t g_updates, g_polls;
static uint32_t g_copy[8];

static struct bs_mmio_event g_log[24576] BS_STATE;
static struct bs_irq_event g_irqs[2048] BS_STATE;
static uint8_t g_ram[16384] BS_STATE;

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

void tick_isr(void);
void tick_stub(void);

void tick_isr(void)
{
    REG32(TIMER0 + T_INTCLEAR) = 1u;
    g_isr_seen ^= g_dma[1 + (g_isr_count & 31u)]; /* a trapped load in a handler */
    g_isr_count++;
}

BS_IRQ_STUB(tick_stub, tick_isr)

__attribute__((section(".isr_vector.device"), used))
const void *const g_device_vectors[TIMER0_IRQ + 1u] = {
    [TIMER0_IRQ] = (const void *)tick_stub,
};

static void fold(uint32_t v)
{
    g_hash = (g_hash ^ v) * 0x01000193u;
}

/* One new transfer: read it every way the trap emulates, write results
 * back into the buffer. */
static void __attribute__((noinline)) process(uint32_t seq)
{
    volatile uint32_t *p = g_dma;
    uint32_t a, b, i;

    /* LDM, 32-bit, increment after (r4-r11 are callee-saved: say so). */
    __asm__ volatile("ldm.w %[p], {r4-r11}\n\t"
                     "eor r4, r4, r5\n\t"
                     "eor r4, r4, r6\n\t"
                     "eor r4, r4, r7\n\t"
                     "add r4, r4, r8\n\t"
                     "add r4, r4, r9\n\t"
                     "eor r4, r4, r10\n\t"
                     "add %[a], r4, r11"
                     : [a] "=r"(a)
                     : [p] "r"(&p[8])
                     : "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "memory");
    fold(a);
    /* LDMDB with writeback, and a 16-bit LDM with writeback. */
    {
        uint32_t x;
        __asm__ volatile("mov r12, %[q]\n\t"
                         "ldmdb r12!, {r1, r2, r3}\n\t"
                         "eor r1, r1, r2, lsl #1\n\t"
                         "eor r1, r1, r3, lsl #2\n\t"
                         "eor %[x], r1, r12"
                         : [x] "=r"(x)
                         : [q] "r"(&p[24])
                         : "r1", "r2", "r3", "r12", "memory");
        fold(x);
    }
    {
        const volatile uint32_t *q = &p[24];
        __asm__ volatile("ldmia %[q]!, {r0, r1}\n\t"
                         "eor %[a], r0, r1"
                         : [q] "+l"(q), [a] "=r"(a)
                         :
                         : "r0", "r1", "memory");
        fold(a ^ (uint32_t)(uintptr_t)q);
    }
    /* LDRD, with an immediate offset and post-indexed. */
    {
        const volatile uint32_t *q = &p[26];
        __asm__ volatile("ldrd %[a], %[b], [%[q], #8]\n\t"
                         "ldrd r2, r3, [%[q]], #16\n\t"
                         "eor %[a], %[a], r2\n\t"
                         "eor %[b], %[b], r3"
                         : [a] "=&r"(a), [b] "=&r"(b), [q] "+r"(q)
                         :
                         : "r2", "r3", "memory");
        fold(a);
        fold(b ^ (uint32_t)(uintptr_t)q);
    }
    /* Byte and halfword loads, signed and unsigned. */
    {
        const volatile uint8_t *bytes = (const volatile uint8_t *)&p[34];
        const volatile int8_t *sbytes = (const volatile int8_t *)&p[38];
        const volatile uint16_t *halves = (const volatile uint16_t *)&p[42];
        for (i = 0; i < 12u; ++i) {
            fold(bytes[i] + (uint32_t)(int32_t)sbytes[i] + halves[i]);
        }
    }
    /* A copy the compiler writes as it likes. */
    for (i = 0; i < 8u; ++i) {
        g_copy[i] = p[48 + i];
    }
    for (i = 0; i < 8u; ++i) {
        fold(g_copy[i]); /* every load must matter: the corruption test */
    }
    fold(p[0] ^ seq);

    /* Stores into the CPU's part of the buffer, then read back. */
    p[56] = seq;
    ((volatile uint16_t *)&p[57])[1] = (uint16_t)g_hash;
    ((volatile uint8_t *)&p[57])[0] = (uint8_t)seq;
    {
        volatile uint32_t *q = &p[58];
        uint32_t x = g_hash, y = ~g_hash;
        __asm__ volatile("strd %[x], %[y], [%[q]]" ::[x] "r"(x), [y] "r"(y), [q] "r"(q) : "memory");
    }
    {
        volatile uint32_t *q = &p[60];
        __asm__ volatile("mov r0, %[s]\n\t"
                         "mov r1, %[h]\n\t"
                         "stmia %[q]!, {r0, r1}"
                         : [q] "+l"(q)
                         : [s] "r"(seq), [h] "r"(g_hash)
                         : "r0", "r1", "memory");
        __asm__ volatile("mov r2, %[s]\n\t"
                         "mov r3, %[h]\n\t"
                         "stmia.w %[q], {r2, r3}" ::[q] "r"(q), [s] "r"(seq + 1u), [h] "r"(a)
                         : "r2", "r3", "memory");
    }
    fold(p[57] + p[59] + p[61] + p[63]);
}

static uint32_t g_handle;
static uint32_t g_write_ok = 1u;

static void put(const void *data, uint32_t len, void *ctx)
{
    (void)ctx;
    g_write_ok &= semihost_write(g_handle, data, len) == 0;
}

int main(void)
{
    static const char k_name[] = "recording.bsr";
    struct bs_record_config cfg;
    uint32_t last, bytes, i;

    test_uart_init();
    __asm__ volatile("cpsid i" ::: "memory");
    NVIC_IPR(TIMER0_IRQ) = 0x80u;
    REG32(TIMER0 + T_RELOAD) = 200000u;
    REG32(TIMER0 + T_CTRL) = 1u | (1u << 3);
    REG32(NVIC_ISER0) = 1u << TIMER0_IRQ;

    test_puts("dma buffer ");
    test_put_hex((uint32_t)(uintptr_t)g_dma);
    test_puts("\n");
    test_check(bs_record_dma_buffer((const void *)g_dma, sizeof g_dma) == 0, "DMA buffer registered");
    test_check(bs_record_dma_buffer((const void *)&g_dma[1], 128u) != 0,
               "a misaligned DMA buffer is refused");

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
    __asm__ volatile("cpsie i" ::: "memory");

    if (bs_record_begin(&cfg) != 0) {
        test_check(0, "MPU present");
        test_finish();
    }
    /* ---- recorded ---- */
    last = g_dma[0];
    while (g_updates < UPDATES && g_polls < POLLS) {
        uint32_t seq = g_dma[0];
        g_polls++;
        if (seq != last) {
            last = seq;
            g_updates++;
            process(seq);
        }
        for (i = 0; i < 3000u; ++i) { /* work between polls */
            g_hash = g_hash * 33u + i;
        }
    }
    bs_record_end();
    /* ---- not recorded ---- */
    REG32(TIMER0 + T_CTRL) = 0u;
    g_handle = semihost_open_write(k_name, sizeof k_name - 1u);
    bytes = bs_record_write(put, 0);
    semihost_close(g_handle);
    test_puts("dma updates ");
    test_put_u32(g_updates);
    test_puts(" polls ");
    test_put_u32(g_polls);
    test_puts(" interrupts ");
    test_put_u32(g_isr_count);
    test_puts("\n");
    test_check(bytes != 0u && g_write_ok != 0u, "recording.bsr written");
    test_check(g_updates == UPDATES, "the DMA delivered every update");
    test_finish();
    return 0;
}
