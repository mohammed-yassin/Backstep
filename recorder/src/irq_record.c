/*
 * Interrupt-position recording (EXPERIMENTAL). See backstep_irq.h.
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "backstep.h"
#include "backstep_irq.h"

/* In .backstep (see BS_STATE). */
static struct bs_irq_event *s_log BS_STATE;
/* Event n goes to s_log[n & s_mask] while s_room is not zero (as in
 * mpu_trap.c); events from s_floor on may be looked back at. */
static uint32_t s_mask BS_STATE;
static uint32_t s_shift BS_STATE;
static uint32_t s_room BS_STATE;
static uint32_t s_floor BS_STATE;
static uint32_t (*s_full)(uint32_t count) BS_STATE;
static uint32_t s_dropped BS_STATE;
static volatile uint32_t s_count BS_STATE;
static const volatile uint32_t *s_mmio BS_STATE;
static const uint32_t *s_stack_top BS_STATE;
static uint32_t s_active BS_STATE;

uint32_t bs_stack_hash(const uint32_t *words, uint32_t count)
{
    uint32_t h = 0x811C9DC5u;
    while (count-- != 0u) {
        h = (h ^ *words++) * 0x01000193u;
    }
    return h;
}

void bs_irq_record_start(struct bs_irq_event *log, uint32_t capacity,
                         const volatile uint32_t *mmio_counter,
                         const void *stack_top)
{
    s_stack_top = (const uint32_t *)stack_top;
    s_log = log;
    s_mask = 0xFFFFFFFFu;
    s_shift = 31u;
    s_room = log != 0 ? capacity : 0u;
    s_full = 0;
    s_floor = 0u;
    s_dropped = 0u;
    s_mmio = mmio_counter;
    s_count = 0u;
    s_active = 1u;
}

int bs_irq_record_start_ring(struct bs_irq_event *ring, uint32_t capacity, uint32_t room,
                             uint32_t (*full)(uint32_t count),
                             const volatile uint32_t *mmio_counter, const void *stack_top)
{
    if (ring == 0 || capacity == 0u || (capacity & (capacity - 1u)) != 0u || room > capacity) {
        return -1;
    }
    bs_irq_record_start(ring, room, mmio_counter, stack_top);
    s_mask = capacity - 1u;
    for (s_shift = 0u; (1u << s_shift) != capacity; ++s_shift) {
    }
    s_full = full;
    return 0;
}

void bs_irq_record_set_room(uint32_t room, uint32_t floor)
{
    s_room = room;
    s_floor = floor;
}

uint32_t bs_irq_record_dropped(void)
{
    return s_dropped;
}

uint32_t bs_irq_record_count(void)
{
    return s_count;
}

void bs_irq_record_stop(void)
{
    s_active = 0u;
}

/* FPCCR, if CPACR gives any access to the FPU (CPACR and FPCCR are
 * System Control Space registers: no FP instruction, so no lazy state
 * preservation). Not on the host, where the unit tests run. */
static uint32_t read_fpccr(void)
{
#if defined(__arm__)
    if (((*(volatile const uint32_t *)0xE000ED88u >> 20) & 3u) != 0u) {
        return *(volatile const uint32_t *)0xE000EF34u;
    }
#endif
    return BS_IRQ_NO_FPCCR;
}

void bs_irq_record(const uint32_t *callee, const uint32_t *frame, uint32_t ipsr,
                   uint32_t stub_address)
{
    struct bs_irq_event *e;
    uint32_t n = s_count, i, xpsr, mmio, words_in_frame, pad;

    if (s_active == 0u) {
        return;
    }
    /* Interrupts are masked (the stub's first instruction did it). Events
     * without room (all of them, without a log) are counted only, which
     * makes the recording unusable rather than wrong. */
    s_count = n + 1u;
    if (s_room == 0u && s_full != 0) {
        s_room = s_full(n);
    }
    if (s_room == 0u) {
        s_dropped++;
        return;
    }
    s_room--;

    /* If the previous event interrupted this very stub at its first
     * instruction, it preempted this exception before anything of ours
     * ran: our interruption point had the same peripheral-read count, and
     * any reads since then were made by that nested handler. Several
     * interrupts in a row can preempt the stub there (each handler
     * returning to the same first instruction): the first of them has
     * the count of our interruption point. */
    mmio = s_mmio ? *s_mmio : 0u;
    for (i = n; i != s_floor && s_log[(i - 1u) & s_mask].pc == (stub_address & ~1u) &&
                (s_log[(i - 1u) & s_mask].xpsr & 0x1FFu) == (ipsr & 0x1FFu);
         --i) {
        mmio = s_log[(i - 1u) & s_mask].mmio_index;
    }

    e = &s_log[n & s_mask];
    xpsr = frame[7];
    e->r[0] = frame[0];
    e->r[1] = frame[1];
    e->r[2] = frame[2];
    e->r[3] = frame[3];
    for (i = 0; i < 8u; ++i) {
        e->r[4u + i] = callee[i];
    }
    e->r[12] = frame[4];
    e->lr = frame[5];
    e->pc = frame[6];
    /* The frame is 8 words, or 26 with the floating-point part (an
     * extended frame: EXC_RETURN, saved by the stub after r4-r11, has bit 4
     * clear). Bit 9 of the stacked xPSR says the hardware added 4 bytes of
     * padding to align it; it is not part of the interrupted xPSR. */
    words_in_frame = (callee[8] & 0x10u) ? 8u : 26u;
    pad = (xpsr & (1u << 9)) ? 1u : 0u;
    e->sp = (uint32_t)(uintptr_t)(frame + words_in_frame + pad);
    e->xpsr = xpsr & ~(1u << 9);
    e->mmio_index = mmio;
    e->fpccr = read_fpccr();
    {
        /* Live stack of the interrupted code starts right above the frame. */
        const uint32_t *live = frame + words_in_frame + pad;
        uintptr_t avail = (uintptr_t)s_stack_top > (uintptr_t)live
                              ? ((uintptr_t)s_stack_top - (uintptr_t)live) / 4u
                              : 0u;
        uint32_t words = BS_STACK_HASH_BYTES / 4u;
        if (avail < words) {
            words = (uint32_t)avail;
        }
        e->stack_hash = bs_stack_hash(live, words);
    }
    /* The exception number last, with the ring's lap (BS_IRQ_LAP): after
     * a reset, an event with its lap is complete. */
    __asm__ volatile("" ::: "memory");
    e->exception = (ipsr & 0x1FFu) | ((uint32_t)(uint8_t)(n >> s_shift) << 16);
}
