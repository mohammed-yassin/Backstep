/*
 * MPU-based peripheral-read capture (EXPERIMENTAL). See backstep_mmio.h
 * and docs/adr/0003-peripheral-read-capture.md.
 *
 * Target-only code: compiled into firmware for ARMv7-M cores with an MPU.
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "backstep.h"
#include "backstep_mmio.h"
#include "thumb_ldst.h"

#define REG32(addr) (*(volatile uint32_t *)(addr))

#define SCB_SHPR1 REG32(0xE000ED18u)
#define SCB_SHCSR REG32(0xE000ED24u)
#define SCB_CFSR REG32(0xE000ED28u)
#define SCB_HFSR REG32(0xE000ED2Cu)
#define SCB_MMFAR REG32(0xE000ED34u)
#define MPU_TYPE REG32(0xE000ED90u)
#define MPU_CTRL REG32(0xE000ED94u)
#define MPU_RNR REG32(0xE000ED98u)
#define MPU_RBAR REG32(0xE000ED9Cu)
#define MPU_RASR REG32(0xE000EDA0u)

#define SHCSR_MEMFAULTENA (1u << 16)
#define MMFSR_DACCVIOL (1u << 1)
#define MMFSR_MMARVALID (1u << 7)
#define MMFSR_ALL 0xFFu
#define HFSR_FORCED (1u << 30)
#define MPU_CTRL_ENABLE (1u << 0)
#define MPU_CTRL_PRIVDEFENA (1u << 2)

/* MPU region 0 attributes: XN, no access, shared device. The SIZE field
 * encodes 2^(SIZE+1) bytes; the default region is 512 MB (SIZE = 28). */
#define TRAP_RASR_ATTR ((1u << 28) /* XN */ | (0u << 24) /* AP: none */ | \
                        (1u << 18) /* S */ | (1u << 16) /* B */ |          \
                        1u /* ENABLE */)

/* Exception frame pushed by hardware, plus r4-r11 pushed by the stub. */
enum { F_R0, F_R1, F_R2, F_R3, F_R12, F_LR, F_PC, F_XPSR };

/* Set by bs_mmio_trap_enable_region(); in .backstep (see BS_STATE). */
/* Event n goes to log[n & mask] while room is not zero: a plain log has
 * mask all ones and room its capacity; a ring (M9) its capacity minus
 * one, and full() is asked for more room when room runs out. One struct:
 * the capture handler finds it all from one address. */
static struct {
    struct bs_mmio_event *log;
    uint32_t mask;
    uint32_t shift; /* log2 of the ring's size; 31 for a plain log */
    uint32_t room;
    uint32_t (*full)(uint32_t loads);
    volatile struct bs_mmio_trap_stats stats;
} s_ring BS_STATE;
static uint32_t s_region_base BS_STATE;
static uint32_t s_region_size BS_STATE;
/* DMA buffers (bs_mmio_trap_dma_regions): MPU regions 1 and up. */
static struct bs_dma_region s_dma[BS_DMA_REGIONS_MAX] BS_STATE;
static uint32_t s_dma_count BS_STATE;

static inline void barrier(void)
{
    __asm__ volatile("dsb\n\tisb" ::: "memory");
}

static uint32_t *reg_slot(uint32_t *frame, uint32_t *callee, unsigned r)
{
    switch (r) {
    case 0: return &frame[F_R0];
    case 1: return &frame[F_R1];
    case 2: return &frame[F_R2];
    case 3: return &frame[F_R3];
    case 12: return &frame[F_R12];
    case 14: return &frame[F_LR];
    default:
        return (r >= 4u && r <= 11u) ? &callee[r - 4u] : (uint32_t *)0;
    }
}

/* Default: halt visibly instead of corrupting the run. Firmware (and the
 * test suite) may override this weak symbol to report the problem. */
__attribute__((weak)) void bs_mmio_trap_fatal(uint32_t pc, uint32_t reason)
{
    (void)pc;
    (void)reason;
    __asm__ volatile("bkpt 0x42");
    for (;;) {
    }
}

static void stop_core(uint32_t pc, uint32_t reason)
{
    s_ring.stats.unsupported++;
    bs_mmio_trap_fatal(pc, reason);
    for (;;) {
        /* bs_mmio_trap_fatal() must not return; never resume if it does. */
    }
}

static int in_trap_region(uint32_t addr)
{
    uint32_t i;
    if ((addr - s_region_base) < s_region_size) {
        return 1;
    }
    for (i = 0; i < s_dma_count; ++i) {
        if ((addr - s_dma[i].base) < s_dma[i].size) {
            return 1;
        }
    }
    return 0;
}

/* A full ring: the flight recorder frees the oldest part, if it can. */
static __attribute__((noinline)) uint32_t ring_full(uint32_t n)
{
    return s_ring.full != 0 ? s_ring.full(n) : 0u;
}

static inline void log_load(uint32_t addr, uint32_t value, uint32_t pc, uint32_t size)
{
    uint32_t n = s_ring.stats.loads;
    uint32_t room = s_ring.room;
    if (room == 0u) {
        room = ring_full(n);
    }
    if (room != 0u) {
        struct bs_mmio_event *e = &s_ring.log[n & s_ring.mask];
        /* The size and the ring's lap (BS_MMIO_LAP; 0 in a plain log) in
         * one word, stored last: after a reset, an event with its lap is
         * complete. */
        uint32_t last = size | ((n >> s_ring.shift) << 8);
        e->address = addr;
        e->value = value;
        e->pc = pc;
        __asm__ volatile("" ::: "memory");
        __builtin_memcpy(&e->size, &last, sizeof last);
        s_ring.room = room - 1u;
    } else {
        s_ring.stats.dropped++;
    }
    s_ring.stats.loads = n + 1u;
}

/*
 * LDM/STM and LDRD/STRD (DMA buffers, M7): several words, in address
 * order. Kept apart from the single-access path, which every peripheral
 * access takes, so that path stays as short as it was.
 */
static __attribute__((noinline)) void handle_multiple(uint32_t *frame, uint32_t *callee,
                                                      const struct bs_ldst *insn,
                                                      uint32_t fault_addr)
{
    uint32_t pc = frame[F_PC];
    uint32_t *rn = reg_slot(frame, callee, insn->rn), *slots[15];
    uint32_t addr, new_rn, values[15];
    uint32_t ctrl, k, r;

    if (insn->mode == BS_ADDR_MULTIPLE) {
        for (k = 0, r = 0; r < 15u; ++r) {
            if ((insn->reglist >> r) & 1u) {
                slots[k++] = reg_slot(frame, callee, r);
            }
        }
    } else {
        slots[0] = reg_slot(frame, callee, insn->rt);
        slots[1] = reg_slot(frame, callee, insn->rt2);
    }
    if (rn == 0) {
        stop_core(pc, BS_MMIO_FATAL_UNSUPPORTED_INSN);
    }
    for (k = 0; k < insn->count; ++k) {
        if (slots[k] == 0) {
            stop_core(pc, BS_MMIO_FATAL_UNSUPPORTED_INSN);
        }
    }
    bs_ldst_address(insn, *rn, *rn, &addr, &new_rn);
    /* The hardware reports the first word that faulted. */
    if ((fault_addr - addr) >= 4u * insn->count || (fault_addr & 3u) != (addr & 3u)) {
        stop_core(pc, BS_MMIO_FATAL_ADDRESS_MISMATCH);
    }

    ctrl = MPU_CTRL;
    MPU_CTRL = 0u;
    barrier();
    for (k = 0; k < insn->count; ++k) {
        volatile uint32_t *a = (volatile uint32_t *)(addr + 4u * k);
        if (insn->is_load) {
            values[k] = *a;
        } else {
            *a = *slots[k];
        }
    }
    MPU_CTRL = ctrl;
    barrier();

    for (k = 0; k < insn->count; ++k) {
        uint32_t a = addr + 4u * k;
        if (!in_trap_region(a)) {
            continue; /* ordinary memory: replay reads it itself */
        }
        if (insn->is_load) {
            log_load(a, values[k], pc, 4u);
        } else {
            s_ring.stats.stores++;
        }
    }
    /* Writeback before the loaded registers (the decoder rejects
     * writeback to a loaded register; a 16-bit LDM with its base listed
     * has no writeback). */
    *rn = new_rn;
    if (insn->is_load) {
        for (k = 0; k < insn->count; ++k) {
            *slots[k] = values[k];
        }
    }
}

/*
 * Emulate the faulting access: a peripheral register or a DMA buffer.
 * Returns 1 if handled, 0 if the fault was not ours (caller then treats
 * it as a real fault).
 */
static int handle(uint32_t *frame, uint32_t *callee)
{
    uint32_t mmfsr = SCB_CFSR & MMFSR_ALL;
    uint32_t fault_addr = SCB_MMFAR;
    uint32_t pc = frame[F_PC];
    const uint16_t *code = (const uint16_t *)pc;
    struct bs_ldst insn;
    uint32_t *rt, *rn, *rm;
    uint32_t addr, new_rn, value = 0u;
    uint32_t ctrl;

    if ((mmfsr & (MMFSR_DACCVIOL | MMFSR_MMARVALID)) !=
            (MMFSR_DACCVIOL | MMFSR_MMARVALID) ||
        !in_trap_region(fault_addr)) {
        return 0;
    }

    if (bs_decode_ldst(code[0], bs_thumb_is_32bit(code[0]) ? code[1] : 0u,
                       &insn) != BS_LDST_OK) {
        stop_core(pc, BS_MMIO_FATAL_UNSUPPORTED_INSN);
    }
    if (insn.count != 1u) {
        handle_multiple(frame, callee, &insn, fault_addr);
    } else {
        rt = reg_slot(frame, callee, insn.rt);
        rn = reg_slot(frame, callee, insn.rn);
        rm = insn.offset_is_register ? reg_slot(frame, callee, insn.rm) : rn;
        if (rt == 0 || rn == 0 || rm == 0) {
            stop_core(pc, BS_MMIO_FATAL_UNSUPPORTED_INSN);
        }
        bs_ldst_address(&insn, *rn, *rm, &addr, &new_rn);
        if (addr != fault_addr) {
            /* Decoder and hardware disagree: never guess. */
            stop_core(pc, BS_MMIO_FATAL_ADDRESS_MISMATCH);
        }

        /* Perform the access with the MPU off, exactly once, at its size. */
        ctrl = MPU_CTRL;
        MPU_CTRL = 0u;
        barrier();
        if (insn.is_load) {
            switch (insn.size) {
            case 1: value = *(volatile uint8_t *)addr; break;
            case 2: value = *(volatile uint16_t *)addr; break;
            default: value = *(volatile uint32_t *)addr; break;
            }
        } else {
            switch (insn.size) {
            case 1: *(volatile uint8_t *)addr = (uint8_t)*rt; break;
            case 2: *(volatile uint16_t *)addr = (uint16_t)*rt; break;
            default: *(volatile uint32_t *)addr = *rt; break;
            }
        }
        MPU_CTRL = ctrl;
        barrier();

        if (insn.is_load) {
            log_load(addr, value, pc, insn.size);
            if (insn.sign_extend) {
                value = insn.size == 1u ? (uint32_t)(int32_t)(int8_t)value
                                        : (uint32_t)(int32_t)(int16_t)value;
            }
        } else {
            s_ring.stats.stores++;
        }

        /* Writeback happens before the load result, matching the hardware
         * when Rn != Rt (Rn == Rt with writeback is rejected by the
         * decoder). */
        *rn = new_rn;
        if (insn.is_load) {
            *rt = value;
        }
    }
    frame[F_PC] = pc + insn.length;
    frame[F_XPSR] = bs_xpsr_it_advance(frame[F_XPSR]);
    SCB_CFSR = mmfsr; /* write-one-to-clear */
    return 1;
}

void bs_mmio_trap_memmanage(uint32_t *frame, uint32_t *callee);
void bs_mmio_trap_hardfault(uint32_t *frame, uint32_t *callee);

void bs_mmio_trap_memmanage(uint32_t *frame, uint32_t *callee)
{
    if (!handle(frame, callee)) {
        stop_core(frame[F_PC], BS_MMIO_FATAL_REAL_FAULT);
    }
}

void bs_mmio_trap_hardfault(uint32_t *frame, uint32_t *callee)
{
    /* Escalated MemManage: the access happened at a priority that could
     * not take MemManage (e.g. an interrupt at priority 0). */
    if ((SCB_HFSR & HFSR_FORCED) && handle(frame, callee)) {
        SCB_HFSR = HFSR_FORCED;
        return;
    }
    stop_core(frame[F_PC], BS_MMIO_FATAL_REAL_FAULT);
}

/*
 * Naked entry stubs: pick the stack that holds the exception frame, save
 * r4-r11 so the C handler can read and modify them, and restore them on
 * the way out. Before returning they zero BS_TRAP_STACK_BYTES below the
 * handler's stack top: the capture then leaves exactly the exception frame
 * and zeros in the dead stack, which replay reproduces (it does not run
 * the capture), so replayed memory equals the chip's everywhere.
 */
#define BS_FAULT_STUB(name, c_handler)                                       \
    __attribute__((naked)) void name(void)                                   \
    {                                                                        \
        __asm__ volatile("tst lr, #4\n\t"                                   \
                         "ite eq\n\t"                                        \
                         "mrseq r0, msp\n\t"                                 \
                         "mrsne r0, psp\n\t"                                 \
                         "push {r4-r11, lr}\n\t"                             \
                         "sub sp, #4\n\t" /* keep 8-byte stack alignment */  \
                         "add r1, sp, #4\n\t"                                \
                         "bl " #c_handler "\n\t"                             \
                         /* zero 480 bytes below the saved registers ... */  \
                         "mov r0, sp\n\t"                                    \
                         "sub r1, r0, #480\n\t"                              \
                         "mov.w r4, #0\n\t"                                  \
                         "mov.w r5, #0\n\t"                                  \
                         "mov.w r6, #0\n\t"                                  \
                         "mov.w r7, #0\n\t"                                  \
                         "mov.w r8, #0\n\t"                                  \
                         "mov.w r9, #0\n\t"                                  \
                         "mov.w r10, #0\n\t"                                 \
                         "mov.w r11, #0\n\t"                                 \
                         "1: stmdb r0!, {r4-r11}\n\t"                        \
                         "stmdb r0!, {r4-r11}\n\t"                           \
                         "stmdb r0!, {r4-r11}\n\t"                           \
                         "cmp r0, r1\n\t"                                    \
                         "bne 1b\n\t"                                        \
                         "add sp, #4\n\t"                                    \
                         "pop {r4-r11, lr}\n\t"                              \
                         /* ... and the 40 bytes they and the pad used */    \
                         "mov r0, sp\n\t"                                    \
                         "mov.w r1, #0\n\t"                                  \
                         "mov.w r2, #0\n\t"                                  \
                         "mov.w r3, #0\n\t"                                  \
                         "mov.w r12, #0\n\t"                                 \
                         "stmdb r0!, {r1-r3, r12}\n\t"                       \
                         "stmdb r0!, {r1-r3, r12}\n\t"                       \
                         "strd r1, r2, [r0, #-8]\n\t"                        \
                         "bx lr\n\t");                                       \
    }

BS_FAULT_STUB(bs_memmanage_handler, bs_mmio_trap_memmanage)
BS_FAULT_STUB(bs_hardfault_handler, bs_mmio_trap_hardfault)

int bs_mmio_trap_enable_region(struct bs_mmio_event *log, uint32_t capacity,
                               uint32_t base, uint32_t size_log2)
{
    uint32_t size;

    if (((MPU_TYPE >> 8) & 0xFFu) == 0u) {
        return -1; /* no data regions: no MPU */
    }
    if (size_log2 < 5u || size_log2 > 31u) {
        return -1;
    }
    size = 1u << size_log2;
    if ((base & (size - 1u)) != 0u) {
        return -1; /* MPU regions must be aligned to their size */
    }
    s_ring.log = log;
    s_ring.mask = 0xFFFFFFFFu;
    s_ring.shift = 31u;
    s_ring.room = log != 0 ? capacity : 0u;
    s_ring.full = 0;
    s_dma_count = 0u;
    s_region_base = base;
    s_region_size = size;
    s_ring.stats.loads = 0u;
    s_ring.stats.stores = 0u;
    s_ring.stats.dropped = 0u;
    s_ring.stats.unsupported = 0u;

    /* MemManage at the highest configurable priority so it preempts all
     * interrupts that run at a lower (numerically higher) priority. */
    SCB_SHPR1 &= ~0xFFu;
    SCB_SHCSR |= SHCSR_MEMFAULTENA;

    MPU_CTRL = 0u;
    barrier();
    MPU_RNR = 0u;
    MPU_RBAR = base | (1u << 4) /* VALID */ | 0u /* region 0 */;
    MPU_RASR = TRAP_RASR_ATTR | ((size_log2 - 1u) << 1);
    MPU_CTRL = MPU_CTRL_ENABLE | MPU_CTRL_PRIVDEFENA;
    barrier();
    return 0;
}

int bs_mmio_trap_enable(struct bs_mmio_event *log, uint32_t capacity)
{
    return bs_mmio_trap_enable_region(log, capacity, BS_MMIO_REGION_BASE, 29u);
}

int bs_mmio_trap_enable_ring(struct bs_mmio_event *ring, uint32_t capacity, uint32_t room,
                             uint32_t (*full)(uint32_t loads))
{
    if (capacity == 0u || (capacity & (capacity - 1u)) != 0u || room > capacity ||
        bs_mmio_trap_enable(ring, room) != 0) {
        return -1;
    }
    s_ring.mask = capacity - 1u;
    s_ring.shift = 0u;
    while ((1u << s_ring.shift) != capacity) {
        s_ring.shift++;
    }
    s_ring.full = full;
    return 0;
}

void bs_mmio_trap_set_room(uint32_t room)
{
    s_ring.room = room;
}

static int valid_region(uint32_t base, uint32_t size)
{
    return size >= 32u && (size & (size - 1u)) == 0u && (base & (size - 1u)) == 0u;
}

static uint32_t log2_of(uint32_t size)
{
    uint32_t n = 0u;
    while ((1u << n) < size) {
        n++;
    }
    return n;
}

int bs_mmio_trap_dma(const struct bs_dma_region *regions, uint32_t n)
{
    uint32_t i;

    if (n > BS_DMA_REGIONS_MAX || ((MPU_TYPE >> 8) & 0xFFu) < n + 1u) {
        return -1;
    }
    for (i = 0; i < n; ++i) {
        if (!valid_region(regions[i].base, regions[i].size)) {
            return -1;
        }
    }
    MPU_CTRL = 0u;
    barrier();
    for (i = 0; i < n; ++i) {
        s_dma[i] = regions[i];
        /* Higher-numbered regions take precedence; these do not overlap
         * region 0 (peripherals) anyway. */
        MPU_RNR = i + 1u;
        MPU_RBAR = regions[i].base | (1u << 4) /* VALID */ | (i + 1u);
        MPU_RASR = TRAP_RASR_ATTR | ((log2_of(regions[i].size) - 1u) << 1);
    }
    s_dma_count = n;
    MPU_CTRL = MPU_CTRL_ENABLE | MPU_CTRL_PRIVDEFENA;
    barrier();
    return 0;
}

void bs_mmio_trap_disable(void)
{
    uint32_t i;

    MPU_CTRL = 0u;
    barrier();
    for (i = 0; i <= s_dma_count && i <= BS_DMA_REGIONS_MAX; ++i) {
        MPU_RNR = i;
        MPU_RASR = 0u;
    }
    s_dma_count = 0u;
    barrier();
}

const volatile struct bs_mmio_trap_stats *bs_mmio_trap_stats(void)
{
    return &s_ring.stats;
}
