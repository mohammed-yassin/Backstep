/*
 * Backstep interrupt-position recording (EXPERIMENTAL, milestone M1).
 *
 * Replay must deliver each interrupt before exactly the same instruction
 * as on the real chip. The recorder therefore logs, at every interrupt
 * entry, the complete interrupted CPU context: the PC where execution
 * will resume, all core registers, xPSR, and the number of peripheral
 * reads made so far. Replay injects the interrupt at the first point
 * where its emulated state equals that key. See
 * docs/adr/0004-interrupt-position.md for why this is sufficient.
 *
 * Usage: route an exception vector through a stub generated with
 * BS_IRQ_STUB(stub_name, handler_name); the stub records the context and
 * tail-branches to your handler.
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef BACKSTEP_IRQ_H
#define BACKSTEP_IRQ_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

struct bs_irq_event {
    uint32_t exception;   /* IPSR of the exception being entered; bits 23-16:
                             the lap in ring mode (BS_IRQ_LAP), else 0 */
    uint32_t r[13];       /* r0-r12 of the interrupted context */
    uint32_t sp;          /* SP of the interrupted context, before stacking */
    uint32_t lr;          /* LR of the interrupted context */
    uint32_t pc;          /* PC where the interrupted context resumes */
    uint32_t xpsr;        /* xPSR of the interrupted context (pad bit cleared) */
    uint32_t mmio_index;  /* peripheral reads made before this point */
    uint32_t stack_hash;  /* bs_stack_hash() of the live stack top */
    uint32_t fpccr;       /* FPCCR at the stub's entry, or BS_IRQ_NO_FPCCR (M7) */
};

/* In ring mode, event n has BS_IRQ_LAP(n, log2 of the ring size) in bits
 * 23-16 of its exception field, written last (see BS_MMIO_LAP).
 * Recordings store 0 there. */
#define BS_IRQ_LAP(n, shift) ((uint32_t)(uint8_t)((n) >> (shift)) << 16)

/* bs_irq_event.fpccr when the FPU is disabled (CPACR cp10 = 0): there is
 * then no floating-point context to tell apart. With it, replay tells an
 * interrupt that tail-chained from the previous handler (FPCCR as that
 * handler left it) from one that arrived right after the return (FPCCR
 * set by its own entry): the two differ in the floating-point state. */
#define BS_IRQ_NO_FPCCR 0xFFFFFFFFu

/* Bytes of live stack (from the interrupted SP upwards) folded into
 * stack_hash. Optimised code may keep loop state in stack slots while
 * every register is unchanged between iterations; the hash tells such
 * iterations apart (docs/adr/0004-interrupt-position.md). */
#define BS_STACK_HASH_BYTES 128u

/* Dead stack below the stub's SP that the stub zeroes after
 * bs_irq_record() returns: at least the stack bs_irq_record() and
 * bs_stack_hash() use (80 bytes at -O0 with GCC; checked by
 * scripts/check-stack-usage.py). The stub stores 8 x 16 bytes. */
#define BS_IRQ_STUB_SCRATCH_BYTES 128u

/* FNV-1a over 32-bit words; the replay engine computes the same. */
uint32_t bs_stack_hash(const uint32_t *words, uint32_t count);

/* Start recording into log[0..capacity-1] (log may be 0: events are then
 * only counted, as are events beyond the capacity). mmio_counter points at the
 * running count of captured peripheral reads (e.g. the MPU trap's);
 * stack_top is the initial main stack pointer (end of the stack). */
void bs_irq_record_start(struct bs_irq_event *log, uint32_t capacity,
                         const volatile uint32_t *mmio_counter,
                         const void *stack_top);
uint32_t bs_irq_record_count(void);

/* Events counted but not stored (no room). */
uint32_t bs_irq_record_dropped(void);

/*
 * Ring mode (M9, the flight recorder): event n goes to
 * ring[n % capacity], capacity a power of two; room events may be stored,
 * then full(count) returns the new room (0 drops events). Events from
 * floor on may be looked back at (the stub-entry chains); set_room() sets
 * both, as the caller frees the oldest part of the ring.
 */
int bs_irq_record_start_ring(struct bs_irq_event *ring, uint32_t capacity, uint32_t room,
                             uint32_t (*full)(uint32_t count),
                             const volatile uint32_t *mmio_counter, const void *stack_top);
void bs_irq_record_set_room(uint32_t room, uint32_t floor);

/* Stop recording (later interrupts are neither logged nor counted). */
void bs_irq_record_stop(void);

/* Called by the stubs; not for direct use. callee holds r4-r11 and then
 * the EXC_RETURN value the exception entered with (its bit 4 tells a basic
 * frame from an extended, floating-point one). */
void bs_irq_record(const uint32_t *callee, const uint32_t *frame,
                   uint32_t ipsr, uint32_t stub_address);

/*
 * Naked entry stub: masks interrupts at its very first instruction, saves
 * r4-r11 (the hardware already stacked r0-r3, r12, lr, pc, xpsr), records
 * the context, restores r4-r11 and lr, unmasks, and tail-branches to the
 * real handler with the original EXC_RETURN in lr. The handler starts with
 * r0-r3, r12 and the APSR flags zero (they are scratch at a handler's
 * entry), and the 256 bytes of dead stack bs_irq_record() used are zeroed,
 * so neither registers nor memory depend on what the recorder computed:
 * replay, which runs the same stub without recording, sees the same state.
 *
 * A higher-priority interrupt can still arrive before that first
 * instruction; bs_irq_record() detects this case (the inner event resumes
 * at this stub's first instruction) and gives the outer event the
 * peripheral-read count of its true interruption point.
 * The interrupted code may run on either stack: its frame is on the
 * process stack (PSP) when EXC_RETURN bit 2 says so, as under an RTOS
 * (M8). The stub itself always runs on the main stack.
 */
#define BS_IRQ_STUB(stub, handler)                                           \
    __attribute__((naked)) void stub(void)                                   \
    {                                                                        \
        __asm__ volatile("cpsid i\n\t"                                       \
                         "push {r4-r11, lr}\n\t"                             \
                         "sub sp, #4\n\t"                                    \
                         "add r0, sp, #4\n\t"                                \
                         "tst lr, #4\n\t" /* frame on the process stack? */  \
                         "ite eq\n\t"                                        \
                         "addeq r1, sp, #40\n\t"                             \
                         "mrsne r1, psp\n\t"                                 \
                         "mrs r2, ipsr\n\t"                                  \
                         "movw r3, #:lower16:" #stub "\n\t"                  \
                         "movt r3, #:upper16:" #stub "\n\t"                  \
                         "bl bs_irq_record\n\t"                              \
                         /* zero BS_IRQ_STUB_SCRATCH_BYTES below SP, what */ \
                         /* bs_irq_record used, and the scratch registers */ \
                         "mov r3, sp\n\t"                                    \
                         "mov.w r0, #0\n\t"                                  \
                         "mov.w r1, #0\n\t"                                  \
                         "mov.w r2, #0\n\t"                                  \
                         "mov.w r12, #0\n\t"                                 \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "mov.w r3, #0\n\t"                                  \
                         "msr apsr_nzcvqg, r0\n\t"                           \
                         "add sp, #4\n\t"                                    \
                         "pop {r4-r11, lr}\n\t"                              \
                         "cpsie i\n\t"                                       \
                         "b " #handler "\n\t");                              \
    }

/*
 * The same stub for every interrupt at once (M7, used by backstep_cube.h):
 * after recording, it branches to table[IPSR], the handler the vector
 * table had for the exception being entered. The handler starts with r3
 * and the APSR flags zero, r12 holding its own address.
 */
#define BS_IRQ_DISPATCH(stub, table)                                         \
    __attribute__((naked)) void stub(void)                                   \
    {                                                                        \
        __asm__ volatile("cpsid i\n\t"                                       \
                         "push {r4-r11, lr}\n\t"                             \
                         "sub sp, #4\n\t"                                    \
                         "add r0, sp, #4\n\t"                                \
                         "tst lr, #4\n\t" /* frame on the process stack? */  \
                         "ite eq\n\t"                                        \
                         "addeq r1, sp, #40\n\t"                             \
                         "mrsne r1, psp\n\t"                                 \
                         "mrs r2, ipsr\n\t"                                  \
                         "movw r3, #:lower16:" #stub "\n\t"                  \
                         "movt r3, #:upper16:" #stub "\n\t"                  \
                         "bl bs_irq_record\n\t"                              \
                         "mov r3, sp\n\t"                                    \
                         "mov.w r0, #0\n\t"                                  \
                         "mov.w r1, #0\n\t"                                  \
                         "mov.w r2, #0\n\t"                                  \
                         "mov.w r12, #0\n\t"                                 \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "stmdb r3!, {r0-r2, r12}\n\t"                       \
                         "msr apsr_nzcvqg, r0\n\t"                           \
                         "add sp, #4\n\t"                                    \
                         "pop {r4-r11, lr}\n\t"                              \
                         "mrs r12, ipsr\n\t"                                 \
                         "movw r3, #:lower16:" #table "\n\t"                 \
                         "movt r3, #:upper16:" #table "\n\t"                 \
                         "ldr r12, [r3, r12, lsl #2]\n\t"                    \
                         "mov.w r3, #0\n\t"                                  \
                         "cpsie i\n\t"                                       \
                         "bx r12\n\t");                                      \
    }

#ifdef __cplusplus
}
#endif

#endif /* BACKSTEP_IRQ_H */
