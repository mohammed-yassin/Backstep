/*
 * Backstep in an STM32CubeIDE project (M7). See backstep_cube.h and
 * docs/CUBEIDE.md.
 *
 * Target-only code (ARMv7-M with an MPU).
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "backstep_cube.h"

#include "backstep.h"
#include "backstep_irq.h"
#include "backstep_mmio.h"

#define REG32(a) (*(volatile uint32_t *)(a))
#define SCB_VTOR REG32(0xE000ED08u)

/* From the CubeIDE linker script (and the one line Backstep adds). */
extern uint32_t _sidata, _sdata, _edata, _ebss, _estack;
extern uint32_t _sbackstep, _ebackstep;

static struct bs_mmio_event g_cube_log[BS_CUBE_LOG_EVENTS] BS_STATE;
static struct bs_irq_event g_cube_irqs[BS_CUBE_IRQ_EVENTS] BS_STATE;
static uint8_t g_cube_ram[BS_CUBE_RAM_BYTES] BS_STATE;

/* The vector table in RAM, and the handlers it replaced. Both are the
 * program's memory (.bss), so the recording's snapshot holds them and
 * replay takes interrupts through them as the chip did. VTOR needs the
 * table aligned to its size rounded up to a power of two. */
typedef void (*bs_vector)(void);
static bs_vector g_cube_vectors[BS_CUBE_VECTORS] __attribute__((aligned(4u * BS_CUBE_VECTORS)));
bs_vector bs_cube_handlers[BS_CUBE_VECTORS];
static uint32_t g_cube_flash_vectors; /* where the vector table was */

void bs_cube_irq(void);
BS_IRQ_DISPATCH(bs_cube_irq, bs_cube_handlers)

/* Before main() (CubeIDE's startup runs constructors): .backstep is not
 * zeroed by that startup code, and the recorder needs it zero. */
__attribute__((constructor)) static void bs_cube_zero_state(void)
{
    uint32_t *p;
    for (p = &_sbackstep; p < &_ebackstep; ++p) {
        *p = 0u;
    }
}

static void install_vectors(void)
{
    uint32_t vtor = SCB_VTOR, i;
    const volatile uint32_t *flash;

    if (vtor == (uint32_t)(uintptr_t)g_cube_vectors) {
        return;
    }
    /* VTOR 0 is the flash, aliased at address 0 when booting from it:
     * read it at its own address. */
    g_cube_flash_vectors = vtor == 0u ? 0x08000000u : vtor;
    flash = (const volatile uint32_t *)(uintptr_t)g_cube_flash_vectors;
    for (i = 0; i < BS_CUBE_VECTORS; ++i) {
        bs_cube_handlers[i] = (bs_vector)(uintptr_t)flash[i];
        g_cube_vectors[i] = bs_cube_handlers[i];
    }
    g_cube_vectors[3] = bs_hardfault_handler;
    g_cube_vectors[4] = bs_memmanage_handler;
    g_cube_vectors[15] = bs_cube_irq; /* SysTick: the HAL's tick */
    for (i = 16; i < BS_CUBE_VECTORS; ++i) {
        g_cube_vectors[i] = bs_cube_irq;
    }
    __asm__ volatile("dsb" ::: "memory");
    SCB_VTOR = (uint32_t)(uintptr_t)g_cube_vectors;
    __asm__ volatile("dsb\n\tisb" ::: "memory");
}

int bs_cube_record_start(void)
{
    struct bs_record_config cfg;
    uintptr_t top = (uintptr_t)&_estack;
    uintptr_t bottom = top - BS_CUBE_STACK_BYTES;

    install_vectors();
    /* The stack area must not reach into the recorder's own memory. */
    if (bottom < (uintptr_t)&_ebackstep && top > (uintptr_t)&_sbackstep) {
        bottom = (uintptr_t)&_ebackstep;
    }
    cfg.target_id = BS_CUBE_TARGET;
    cfg.image_start = (const void *)(uintptr_t)g_cube_flash_vectors; /* vector table first */
    cfg.image_end = (const uint8_t *)&_sidata + ((uintptr_t)&_edata - (uintptr_t)&_sdata);
    cfg.ram_start = &_sdata;
    cfg.ram_end = &_ebss;
    cfg.stack_top = &_estack;
    cfg.stack_bottom = (const void *)bottom;
    cfg.log = g_cube_log;
    cfg.log_capacity = BS_CUBE_LOG_EVENTS;
    cfg.ram_buffer = g_cube_ram;
    cfg.ram_buffer_capacity = BS_CUBE_RAM_BYTES;
    cfg.irq_log = g_cube_irqs;
    cfg.irq_capacity = BS_CUBE_IRQ_EVENTS;
    return bs_record_begin(&cfg);
}

void bs_cube_record_stop(void)
{
    uint32_t primask;
    __asm__ volatile("mrs %0, primask" : "=r"(primask));
    bs_record_end(); /* leaves interrupts masked */
    __asm__ volatile("msr primask, %0" ::"r"(primask) : "memory");
}

struct hex_out {
    void (*put)(const char *text, uint32_t length, void *ctx);
    void *ctx;
    char line[65];
    uint32_t column;
    uint32_t crc;
};

static void put_text(struct hex_out *o, const char *s)
{
    uint32_t n = 0;
    while (s[n] != '\0') {
        n++;
    }
    o->put(s, n, o->ctx);
}

static void put_number(struct hex_out *o, uint32_t v, int hex)
{
    static const char digits[] = "0123456789ABCDEF";
    char buf[12];
    int i = 11;
    buf[i] = '\0';
    if (hex) {
        int k;
        for (k = 0; k < 8; ++k) {
            buf[--i] = digits[v & 0xFu];
            v >>= 4;
        }
        buf[--i] = 'x';
        buf[--i] = '0';
    } else {
        do {
            buf[--i] = (char)('0' + v % 10u);
            v /= 10u;
        } while (v != 0u);
    }
    put_text(o, &buf[i]);
}

static void crc_piece(const void *data, uint32_t len, void *ctx)
{
    struct hex_out *o = (struct hex_out *)ctx;
    o->crc = bs_crc32_update(o->crc, data, len);
}

static void hex_piece(const void *data, uint32_t len, void *ctx)
{
    static const char digits[] = "0123456789ABCDEF";
    struct hex_out *o = (struct hex_out *)ctx;
    const uint8_t *p = (const uint8_t *)data;
    uint32_t i;
    for (i = 0; i < len; ++i) {
        o->line[o->column++] = digits[p[i] >> 4];
        o->line[o->column++] = digits[p[i] & 0xFu];
        if (o->column == 64u) {
            o->line[64] = '\n';
            o->put(o->line, 65u, o->ctx);
            o->column = 0u;
        }
    }
}

uint32_t bs_cube_send(void (*put)(const char *text, uint32_t length, void *ctx), void *ctx)
{
    struct hex_out o;
    uint32_t bytes;

    o.put = put;
    o.ctx = ctx;
    o.column = 0u;
    o.crc = 0u;
    bytes = bs_record_write(crc_piece, &o);
    if (bytes == 0u) {
        put_text(&o, "BSREC NONE loads ");
        put_number(&o, bs_mmio_trap_stats()->loads, 0);
        put_text(&o, " dropped ");
        put_number(&o, bs_mmio_trap_stats()->dropped, 0);
        put_text(&o, " interrupts ");
        put_number(&o, bs_irq_record_count(), 0);
        put_text(&o, "\n");
        return 0u;
    }
    put_text(&o, "BSREC BEGIN ");
    put_number(&o, bytes, 0);
    put_text(&o, "\n");
    (void)bs_record_write(hex_piece, &o);
    if (o.column != 0u) {
        o.line[o.column] = '\n';
        put(o.line, o.column + 1u, ctx);
    }
    put_text(&o, "BSREC END ");
    put_number(&o, o.crc, 1);
    put_text(&o, "\n");
    return bytes;
}
