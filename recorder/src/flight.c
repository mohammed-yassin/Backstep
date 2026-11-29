/*
 * Flight recorder (EXPERIMENTAL, milestone M9). See backstep_flight.h and
 * docs/adr/0016-flight-recorder.md.
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "backstep_flight.h"

#include "backstep.h"
#include "bs_pack.h"

#define FL_MAGIC 0x544C4642u /* "BFLT" */
enum { FL_OFF = 0, FL_RUNNING = 1, FL_DONE = 2, FL_FAILED = 3 };

/* Words of a packed snapshot before its RAM: the header, then the
 * floating-point state at the checkpoint. */
#define HEADER_WORDS ((uint32_t)(sizeof(struct bs_snapshot_header) / 4u))
#define FP_WORDS ((uint32_t)(sizeof(struct bs_fp_state) / 4u))

struct segment {
    uint32_t mmio_start; /* the load counter at its snapshot */
    uint32_t irq_start;  /* the interrupt counter at its snapshot */
    uint32_t store_at;   /* its packed snapshot: first store word */
    uint32_t store_words;
};

/* In memory that survives a reset (BS_NOINIT). Only bs_flight_start()
 * makes it valid; a finished recording carries a CRC of all of it. */
static struct {
    uint32_t magic;
    struct bs_flight_config cfg;
    uint32_t image_crc;
    uint32_t cfg_crc; /* of the three fields above, from the start */
    uint32_t state;
    /* The oldest segment (bits 7-0) and how many (bits 15-8), in one word
     * so that a reset never finds them half updated. */
    uint32_t window;
    struct segment seg[BS_FLIGHT_SEGMENTS];
    uint32_t head;   /* the next packed snapshot starts here */
    uint32_t broken; /* the newest segment's events did not all fit */
    struct bs_flight_status status;
    struct bs_cpu_state cpu; /* a checkpoint's registers */
    struct bs_record_end_state end;
    uint32_t open; /* a reset ended the recording: no end state (ADR 0016) */
    struct bs_fp_state fp_end;
    uint32_t mmio_end;
    uint32_t irq_end;
    uint32_t packed_crc; /* of the oldest segment's packed snapshot */
    uint32_t events_crc; /* of the recording's events, both rings */
    uint32_t crc;        /* of everything above */
} g_fl BS_NOINIT;

/* Zeroed at every start-up, unlike g_fl: whether this run records. Zero
 * in replay too, where the checkpoints then do nothing. */
static uint32_t s_running BS_STATE;

/* Built here, then packed. */
static struct bs_snapshot_header s_header BS_STATE;

static uint32_t span(const void *start, const void *end)
{
    return (uint32_t)((uintptr_t)end - (uintptr_t)start);
}

/* Macros, not functions: the ring-full callbacks run on the small stack
 * of an interrupt stub (scripts/check-stack-usage.py, at -O0 too). */
#define FIRST (g_fl.window & 0xFFu)
#define COUNT (g_fl.window >> 8)
#define WINDOW(first, count) ((first) | ((count) << 8))
#define OLDEST (&g_fl.seg[FIRST])
#define NEWEST (&g_fl.seg[(FIRST + COUNT - 1u) % BS_FLIGHT_SEGMENTS])
/* Free space in the rings for the events after the oldest segment's
 * snapshot, given the counters now. */
#define MMIO_ROOM(loads) \
    (COUNT == 0u ? 0u : g_fl.cfg.mmio_ring_count - ((loads) - OLDEST->mmio_start))
#define IRQ_ROOM(irqs) \
    (COUNT == 0u ? 0u : g_fl.cfg.irq_ring_count - ((irqs) - OLDEST->irq_start))
#define EVICT_OLDEST()                                                       \
    do {                                                                     \
        g_fl.window = WINDOW((FIRST + 1u) % BS_FLIGHT_SEGMENTS, COUNT - 1u); \
        g_fl.status.evicted++;                                               \
        g_fl.status.segments = COUNT;                                   \
    } while (0)
/* The newest segment's events did not all fit: it cannot be replayed. */
#define OVERFLOW()                                                           \
    do {                                                                     \
        if (g_fl.broken == 0u) {                                             \
            g_fl.broken = 1u;                                                \
            g_fl.status.overflows++;                                         \
        }                                                                    \
    } while (0)

static void set_rooms(uint32_t loads, uint32_t irqs)
{
    bs_mmio_trap_set_room(MMIO_ROOM(loads));
    bs_irq_record_set_room(IRQ_ROOM(irqs), COUNT == 0u ? irqs : NEWEST->irq_start);
}

/* A ring is full: drop the oldest segments until there is room, keeping
 * the newest (whose events are being recorded). Called by the capture
 * handler and by interrupt stubs, which cannot preempt each other here;
 * each sets the other ring's room, and returns its own. */
static uint32_t mmio_full(uint32_t loads)
{
    uint32_t irqs = bs_irq_record_count(), room;
    while (COUNT >= 2u) {
        EVICT_OLDEST();
        bs_irq_record_set_room(IRQ_ROOM(irqs), NEWEST->irq_start);
        room = MMIO_ROOM(loads);
        if (room != 0u) {
            return room;
        }
    }
    OVERFLOW();
    return 0u;
}

static uint32_t irq_full(uint32_t irqs)
{
    uint32_t loads = bs_mmio_trap_stats()->loads, room;
    while (COUNT >= 2u) {
        EVICT_OLDEST();
        bs_mmio_trap_set_room(MMIO_ROOM(loads));
        room = IRQ_ROOM(irqs);
        if (room != 0u) {
            return room;
        }
    }
    OVERFLOW();
    return 0u;
}

/* The packer is about to write store[position]: if the oldest segment's
 * snapshot starts there, drop it, unless it is the only one left (the
 * history then goes on from it if this snapshot does not fit). */
static int store_room(uint32_t position)
{
    if (COUNT == 0u || position != OLDEST->store_at) {
        return 1;
    }
    if (COUNT == 1u) {
        return 0;
    }
    EVICT_OLDEST();
    return 1;
}

static void pack_words(struct bs_pack_writer *w, const void *data, uint32_t words)
{
    const uint32_t *p = (const uint32_t *)data;
    while (words-- != 0u) {
        bs_pack_word(w, *p++);
    }
}

/* Runs inside bs_snapshot_take(), on stack below the caller's SP, with
 * interrupts masked: packs the snapshot into the store and starts a
 * segment. Touches only .backstep and BS_NOINIT memory. */
static void flight_save(const struct bs_cpu_state *cpu)
{
    struct bs_region regions[2];
    struct bs_pack_writer w;
    uint32_t loads = bs_mmio_trap_stats()->loads, irqs = bs_irq_record_count();
    uint32_t r, length, raw = 0u;

    g_fl.status.checkpoints++;
    if (g_fl.broken != 0u) {
        /* The newest segment lost events: nothing before this point can
         * be replayed. */
        while (COUNT != 0u) {
            EVICT_OLDEST();
        }
        g_fl.broken = 0u;
    }
    if (COUNT == BS_FLIGHT_SEGMENTS) {
        EVICT_OLDEST();
    }
    regions[0].address = (uint32_t)(uintptr_t)g_fl.cfg.ram_start;
    regions[0].length = span(g_fl.cfg.ram_start, g_fl.cfg.ram_end);
    regions[1].address = (uint32_t)(uintptr_t)g_fl.cfg.stack_bottom;
    regions[1].length = span(g_fl.cfg.stack_bottom, g_fl.cfg.stack_top);
    /* No regions: their CRC is computed when the recording is written,
     * from the packed copy, not here with interrupts masked. */
    bs_snapshot_header_build(&s_header, cpu, regions, 0u);
    s_header.region_count = 2u;
    s_header.regions[0] = regions[0];
    s_header.regions[1] = regions[1];

    bs_pack_begin(&w, g_fl.cfg.store, g_fl.cfg.store_words, g_fl.head, store_room);
    pack_words(&w, &s_header, HEADER_WORDS);
    pack_words(&w, &bs_snapshot_fp, FP_WORDS);
    for (r = 0; r < 2u; ++r) {
        /* The part of the stack save() uses is stored as the zeros
         * bs_snapshot_take() leaves there (as in record.c). */
        const uint32_t *src = (const uint32_t *)(uintptr_t)regions[r].address;
        uint32_t a = regions[r].address, end = a + regions[r].length;
        uint32_t lo = cpu->sp - BS_SNAPSHOT_SAVE_BYTES, hi = cpu->sp;
        for (; a < end; a += 4u, ++src) {
            bs_pack_word(&w, a >= lo && a < hi ? 0u : *src);
        }
        raw += regions[r].length;
    }
    length = bs_pack_end(&w);
    g_fl.status.last_raw_bytes = raw;
    if (length == 0u) {
        g_fl.status.failed_snapshots++;
    } else {
        struct segment *s = &g_fl.seg[(FIRST + COUNT) % BS_FLIGHT_SEGMENTS];
        s->mmio_start = loads;
        s->irq_start = irqs;
        s->store_at = g_fl.head;
        s->store_words = length;
        g_fl.window = WINDOW(FIRST, COUNT + 1u); /* after the entry */
        g_fl.status.segments = COUNT;
        g_fl.head = w.at;
        g_fl.status.last_packed_bytes = length * 4u;
    }
    set_rooms(loads, irqs);
}

/*
 * The snapshot below the caller's stack; in replay (s_running zero) and
 * in a handler, nothing. Either way bs_flight_checkpoint() then zeroes
 * the same dead stack and returns the same registers, so replay passes a
 * checkpoint exactly as the chip did. After bs_snapshot_take() returns,
 * nothing here may read recorder state: a replay starting at this
 * checkpoint resumes there.
 */
void bs_flight_checkpoint_c(void)
{
    uint32_t ipsr;
    __asm__ volatile("mrs %0, ipsr" : "=r"(ipsr));
    if (s_running == 0u || ipsr != 0u) {
        return;
    }
    (void)bs_snapshot_take(&g_fl.cpu, flight_save);
}

#define BS_STR2(x) #x
#define BS_STR(x) BS_STR2(x)
#define SCRATCH_IMM 1280 /* BS_FLIGHT_SCRATCH_BYTES, for the assembler */
typedef char scratch_imm_matches[SCRATCH_IMM == BS_FLIGHT_SCRATCH_BYTES ? 1 : -1];

__attribute__((naked)) void bs_flight_checkpoint(void)
{
    __asm__ volatile(
        "push {r4, lr}\n\t"
        "mrs r4, primask\n\t"
        "cpsid i\n\t"
        /* One FP instruction, if this mode may use the FPU, as
         * bs_snapshot_take() would execute: it may create a new
         * floating-point context (CONTROL.FPCA, FPSCR from FPDSCR), which
         * must then happen in replay too, where the snapshot is not taken. */
        ".fpu fpv4-sp-d16\n\t"
        "movw r1, #0xED88\n\t"
        "movt r1, #0xE000\n\t"
        "ldr r1, [r1]\n\t"
        "ubfx r1, r1, #20, #2\n\t"
        "cmp r1, #3\n\t"
        "beq 1f\n\t"
        "cmp r1, #1\n\t"
        "bne 2f\n\t"
        "mrs r1, ipsr\n\t"
        "cbnz r1, 1f\n\t"
        "mrs r1, control\n\t"
        "tst r1, #1\n\t"
        "bne 2f\n\t"
        "1: vmov r1, s0\n\t"
        "2: bl bs_flight_checkpoint_c\n\t"
        /* The dead stack the snapshot code used (BS_FLIGHT_SCRATCH_BYTES),
         * as zeros, on the chip and in replay. */
        "mov r3, sp\n\t"
        "sub r1, r3, #" BS_STR(SCRATCH_IMM) "\n\t"
        "mov.w r2, #0\n\t"
        "3: str r2, [r1], #4\n\t"
        "cmp r1, r3\n\t"
        "bne 3b\n\t"
        /* The scratch registers too, before an interrupt can see them. */
        "mov.w r0, #0\n\t"
        "mov.w r1, #0\n\t"
        "mov.w r3, #0\n\t"
        "mov.w r12, #0\n\t"
        "msr primask, r4\n\t"
        "pop {r4, pc}\n\t");
}

static uint32_t primask(void)
{
    uint32_t v;
    __asm__ volatile("mrs %0, primask" : "=r"(v));
    return v;
}

static int aligned(const void *p)
{
    return ((uintptr_t)p & 3u) == 0u;
}

static int power_of_two(uint32_t n)
{
    return n != 0u && (n & (n - 1u)) == 0u;
}

static uint32_t log2_of(uint32_t n)
{
    uint32_t k = 0u;
    while ((1u << k) != n) {
        ++k;
    }
    return k;
}

/* All ones: a lap no written event carries for 2^24 - 1 laps (the
 * interrupt ring's for 255), and an invalid size and exception number. */
static void fill(uint32_t *words, uint32_t n)
{
    while (n-- != 0u) {
        *words++ = 0xFFFFFFFFu;
    }
}

int bs_flight_start(const struct bs_flight_config *cfg)
{
    uint32_t masked = primask();

    if (!power_of_two(cfg->mmio_ring_count) || !power_of_two(cfg->irq_ring_count) ||
        cfg->mmio_ring == 0 || cfg->irq_ring == 0 || cfg->store == 0 || cfg->store_words < 64u ||
        !aligned(cfg->ram_start) || !aligned(cfg->ram_end) || !aligned(cfg->stack_bottom) ||
        !aligned(cfg->stack_top) || bs_record_dma_count() != 0u) {
        return -1;
    }
    __asm__ volatile("cpsid i" ::: "memory");
    g_fl.state = FL_OFF;
    g_fl.magic = FL_MAGIC;
    g_fl.cfg = *cfg;
    g_fl.image_crc = bs_crc32(cfg->image_start, span(cfg->image_start, cfg->image_end));
    g_fl.cfg_crc = bs_crc32(&g_fl, (uint32_t)((uintptr_t)&g_fl.cfg_crc - (uintptr_t)&g_fl));
    g_fl.window = WINDOW(0u, 0u);
    g_fl.open = 0u;
    g_fl.head = 0u;
    g_fl.broken = 0u;
    {
        static const struct bs_flight_status zero;
        g_fl.status = zero;
    }
    /* No event in the rings carries a lap before it is written (after a
     * reset the end of the events is found from the laps). */
    fill((uint32_t *)cfg->mmio_ring, cfg->mmio_ring_count * (uint32_t)sizeof *cfg->mmio_ring / 4u);
    fill((uint32_t *)cfg->irq_ring, cfg->irq_ring_count * (uint32_t)sizeof *cfg->irq_ring / 4u);
    g_fl.state = FL_RUNNING;
    if (bs_mmio_trap_enable_ring(cfg->mmio_ring, cfg->mmio_ring_count, 0u, mmio_full) != 0 ||
        bs_irq_record_start_ring(cfg->irq_ring, cfg->irq_ring_count, 0u, irq_full,
                                 &bs_mmio_trap_stats()->loads, cfg->stack_top) != 0) {
        bs_mmio_trap_disable();
        g_fl.state = FL_OFF;
        if (masked == 0u) {
            __asm__ volatile("cpsie i" ::: "memory");
        }
        return -1;
    }
    s_running = 1u;
    /* Still masked: nothing is recorded before the first snapshot. */
    bs_flight_checkpoint();
    if (masked == 0u) {
        __asm__ volatile("cpsie i" ::: "memory");
    }
    return 0;
}

/* CRC-32 of [address, address + length) with the BS_SNAPSHOT_SAVE_BYTES
 * below sp taken as zeros (as record.c, without DMA buffers). */
static uint32_t crc_ram(uint32_t crc, uint32_t address, uint32_t length, uint32_t sp)
{
    static const uint8_t zeros[32] = {0};
    uint32_t end = address + length, lo = sp - BS_SNAPSHOT_SAVE_BYTES;
    while (address < end) {
        uint32_t next;
        if (address >= lo && address < sp) {
            next = sp < end ? sp : end;
            while (address < next) {
                uint32_t piece = next - address < sizeof zeros ? next - address : sizeof zeros;
                crc = bs_crc32_update(crc, zeros, piece);
                address += piece;
            }
            continue;
        }
        next = address < lo && lo < end ? lo : end;
        crc = bs_crc32_update(crc, (const void *)(uintptr_t)address, next - address);
        address = next;
    }
    return crc;
}

/* The recording's events, in order, ring by ring. */
static uint32_t events_crc(void)
{
    const struct segment *s = OLDEST;
    uint32_t crc = 0u, i;
    for (i = s->mmio_start; i != g_fl.mmio_end; ++i) {
        crc = bs_crc32_update(crc, &g_fl.cfg.mmio_ring[i & (g_fl.cfg.mmio_ring_count - 1u)],
                              sizeof(struct bs_mmio_event));
    }
    for (i = s->irq_start; i != g_fl.irq_end; ++i) {
        crc = bs_crc32_update(crc, &g_fl.cfg.irq_ring[i & (g_fl.cfg.irq_ring_count - 1u)],
                              sizeof(struct bs_irq_event));
    }
    return crc;
}

static uint32_t state_crc(void)
{
    return bs_crc32(&g_fl, (uint32_t)((uintptr_t)&g_fl.crc - (uintptr_t)&g_fl));
}

static void seal(void);

/* Runs inside the final bs_snapshot_take(), below the caller's SP. */
static void flight_finish(const struct bs_cpu_state *cpu)
{
    struct bs_record_end_state *e = &g_fl.end;
    uint32_t top, bottom, sp;

    if (s_running == 0u) {
        return;
    }
    s_running = 0u;
    bs_mmio_trap_disable();
    bs_irq_record_stop();
    g_fl.fp_end = bs_snapshot_fp;
    g_fl.mmio_end = bs_mmio_trap_stats()->loads;
    g_fl.irq_end = bs_irq_record_count();
    e->region_count = 2u;
    e->regions[0].address = (uint32_t)(uintptr_t)g_fl.cfg.ram_start;
    e->regions[0].length = span(g_fl.cfg.ram_start, g_fl.cfg.ram_end);
    top = (uint32_t)(uintptr_t)g_fl.cfg.stack_top;
    bottom = (uint32_t)(uintptr_t)g_fl.cfg.stack_bottom;
    sp = cpu->sp >= bottom && cpu->sp <= top ? cpu->sp : cpu->msp;
    e->regions[1].address = sp;
    e->regions[1].length = top - sp;
    e->ram_crc32 = crc_ram(0u, e->regions[0].address, e->regions[0].length, cpu->sp);
    e->ram_crc32 = crc_ram(e->ram_crc32, e->regions[1].address, e->regions[1].length, cpu->sp);
    seal();
}

/* The recording is complete: count it, take the CRCs that check it after
 * a reset, and mark it saved. */
static void seal(void)
{
    if (g_fl.broken != 0u || COUNT == 0u) {
        g_fl.state = FL_FAILED;
        return;
    }
    g_fl.status.loads = g_fl.mmio_end - OLDEST->mmio_start;
    g_fl.status.interrupts = g_fl.irq_end - OLDEST->irq_start;
    g_fl.packed_crc = bs_pack_crc(g_fl.cfg.store, g_fl.cfg.store_words, OLDEST->store_at,
                                  OLDEST->store_words);
    g_fl.events_crc = events_crc();
    g_fl.state = FL_DONE;
    g_fl.crc = state_crc();
}

/* An event with its lap was written completely (BS_MMIO_LAP, BS_IRQ_LAP). */
static int mmio_complete(uint32_t i, uint32_t shift)
{
    const struct bs_mmio_event *e = &g_fl.cfg.mmio_ring[i & (g_fl.cfg.mmio_ring_count - 1u)];
    uint32_t lap = e->reserved[0] | ((uint32_t)e->reserved[1] << 8) | ((uint32_t)e->reserved[2] << 16);
    return lap == BS_MMIO_LAP(i, shift) && (e->size == 1u || e->size == 2u || e->size == 4u);
}

static int irq_complete(uint32_t i, uint32_t shift)
{
    const struct bs_irq_event *e = &g_fl.cfg.irq_ring[i & (g_fl.cfg.irq_ring_count - 1u)];
    return (e->exception & ~0x1FFu) == BS_IRQ_LAP(i, shift) && (e->exception & 0x1FFu) >= 2u;
}

/*
 * A reset ended a recording that was running (no bs_flight_stop(): a
 * watchdog, the reset pin, a reset from software). Its events end at the
 * last complete one, found from the laps; the recording has an open end:
 * no end state, and replay runs until it needs a load that is not
 * recorded (ADR 0016). Returns 0 if nothing can be kept.
 */
static int recover(void)
{
    const struct bs_flight_config *c = &g_fl.cfg;
    uint32_t k, i, mshift, ishift;

    if (g_fl.cfg_crc != bs_crc32(&g_fl, (uint32_t)((uintptr_t)&g_fl.cfg_crc - (uintptr_t)&g_fl)) ||
        !power_of_two(c->mmio_ring_count) || !power_of_two(c->irq_ring_count) || COUNT == 0u ||
        COUNT > BS_FLIGHT_SEGMENTS || FIRST >= BS_FLIGHT_SEGMENTS || g_fl.broken != 0u) {
        return 0;
    }
    for (k = 0; k < COUNT; ++k) {
        const struct segment *s = &g_fl.seg[(FIRST + k) % BS_FLIGHT_SEGMENTS];
        if (s->store_at >= c->store_words || s->store_words > c->store_words ||
            s->mmio_start - OLDEST->mmio_start > c->mmio_ring_count ||
            s->irq_start - OLDEST->irq_start > c->irq_ring_count) {
            return 0;
        }
    }
    mshift = log2_of(c->mmio_ring_count);
    ishift = log2_of(c->irq_ring_count);
    for (i = OLDEST->mmio_start; i - OLDEST->mmio_start < c->mmio_ring_count && mmio_complete(i, mshift);
         ++i) {
    }
    g_fl.mmio_end = i;
    for (i = OLDEST->irq_start; i - OLDEST->irq_start < c->irq_ring_count && irq_complete(i, ishift) &&
                                c->irq_ring[i & (c->irq_ring_count - 1u)].mmio_index - OLDEST->mmio_start <=
                                    g_fl.mmio_end - OLDEST->mmio_start;
         ++i) {
    }
    g_fl.irq_end = i;
    if (g_fl.mmio_end - OLDEST->mmio_start < NEWEST->mmio_start - OLDEST->mmio_start ||
        g_fl.irq_end - OLDEST->irq_start < NEWEST->irq_start - OLDEST->irq_start) {
        return 0; /* the newest segment's start is not among the events */
    }
    {
        static const struct bs_record_end_state no_end;
        static const struct bs_fp_state no_fp;
        g_fl.end = no_end;
        g_fl.fp_end = no_fp;
    }
    g_fl.open = 1u;
    seal();
    return g_fl.state == FL_DONE;
}

void bs_flight_stop(void)
{
    uint32_t masked = primask();

    __asm__ volatile("cpsid i" ::: "memory");
    /* Replay stops at the entry of this bs_snapshot_take() call. */
    (void)bs_snapshot_take(&g_fl.end.cpu, flight_finish);
    if (masked == 0u) {
        __asm__ volatile("cpsie i" ::: "memory");
    }
}

int bs_flight_saved(void)
{
    const struct bs_flight_config *c = &g_fl.cfg;
    if (g_fl.magic != FL_MAGIC || s_running != 0u ||
        g_fl.image_crc != bs_crc32(c->image_start, span(c->image_start, c->image_end))) {
        return 0;
    }
    if (g_fl.state == FL_RUNNING && !recover()) {
        g_fl.state = FL_FAILED;
        return 0;
    }
    return g_fl.state == FL_DONE && g_fl.crc == state_crc() && COUNT != 0u &&
           COUNT <= BS_FLIGHT_SEGMENTS && FIRST < BS_FLIGHT_SEGMENTS;
}

void bs_flight_discard(void)
{
    g_fl.magic = 0u;
    g_fl.state = FL_OFF;
}

const struct bs_flight_status *bs_flight_status(void)
{
    return &g_fl.status;
}

/* ---- Writing the recording ---------------------------------------- */

struct writer {
    void (*put)(const void *data, uint32_t len, void *ctx);
    void *ctx;
    uint32_t file_crc;
    uint32_t chunk_crc;
    uint32_t bytes;
};

static void emit(struct writer *w, const void *data, uint32_t len)
{
    w->file_crc = bs_crc32_update(w->file_crc, data, len);
    w->bytes += len;
    w->put(data, len, w->ctx);
}

static void chunk_begin(struct writer *w, uint32_t type, uint32_t len)
{
    uint32_t head[2];
    head[0] = type;
    head[1] = len;
    emit(w, head, sizeof head);
    w->chunk_crc = 0u;
}

static void chunk_data(struct writer *w, const void *data, uint32_t len)
{
    emit(w, data, len);
    w->chunk_crc = bs_crc32_update(w->chunk_crc, data, len);
}

static void chunk_end(struct writer *w)
{
    uint32_t crc = w->chunk_crc;
    emit(w, &crc, sizeof crc);
}

static void chunk(struct writer *w, uint32_t type, const void *data, uint32_t len)
{
    chunk_begin(w, type, len);
    chunk_data(w, data, len);
    chunk_end(w);
}

/* The oldest snapshot's FP state, unpacked when the recording is written
 * (and its header, into s_header: checkpoints are over by then). */
static struct bs_fp_state s_start_fp BS_STATE;

static void unpack_words(struct bs_unpack_reader *r, void *data, uint32_t words)
{
    uint32_t *p = (uint32_t *)data;
    while (words-- != 0u) {
        *p++ = bs_unpack_word(r);
    }
}

static uint32_t ram_words(void)
{
    return (span(g_fl.cfg.ram_start, g_fl.cfg.ram_end) +
            span(g_fl.cfg.stack_bottom, g_fl.cfg.stack_top)) /
           4u;
}

/* Unpack the oldest snapshot's header and FP state, check them, and
 * compute the CRC of its RAM. 0 if it does not check out. */
static int check_snapshot(uint32_t *regions_crc)
{
    const struct segment *s = OLDEST;
    struct bs_unpack_reader r;
    uint32_t i, crc = 0u;

    if (bs_pack_crc(g_fl.cfg.store, g_fl.cfg.store_words, s->store_at, s->store_words) !=
        g_fl.packed_crc) {
        return 0;
    }
    bs_unpack_begin(&r, g_fl.cfg.store, g_fl.cfg.store_words, s->store_at, s->store_words);
    unpack_words(&r, &s_header, HEADER_WORDS);
    unpack_words(&r, &s_start_fp, FP_WORDS);
    if (s_header.magic != BS_SNAPSHOT_MAGIC || s_header.region_count != 2u ||
        s_header.header_bytes != sizeof s_header ||
        (s_header.regions[0].length + s_header.regions[1].length) / 4u != ram_words()) {
        return 0;
    }
    for (i = ram_words(); i != 0u; --i) {
        uint32_t v = bs_unpack_word(&r);
        crc = bs_crc32_update(crc, &v, 4u);
    }
    if (r.failed != 0u || r.left != 0u || r.n != 0u) {
        return 0;
    }
    *regions_crc = crc;
    return 1;
}


uint32_t bs_flight_write(void (*put)(const void *data, uint32_t len, void *ctx), void *ctx)
{
    struct writer w;
    struct bs_unpack_reader r;
    const struct segment *s;
    uint32_t header[4], words[4], regions_crc, i;

    if (!bs_flight_saved() || events_crc() != g_fl.events_crc || !check_snapshot(&regions_crc)) {
        return 0u;
    }
    s = OLDEST;
    w.put = put;
    w.ctx = ctx;
    w.file_crc = 0u;
    w.bytes = 0u;
    header[0] = BS_REC_MAGIC;
    header[1] = g_fl.open != 0u ? BS_REC_VERSION_OPEN : BS_REC_VERSION;
    header[2] = sizeof header;
    header[3] = 7u; /* chunks */
    emit(&w, header, sizeof header);
    words[0] = g_fl.cfg.target_id;
    words[1] = g_fl.image_crc;
    words[2] = (uint32_t)(uintptr_t)g_fl.cfg.image_start;
    words[3] = span(g_fl.cfg.image_start, g_fl.cfg.image_end);
    chunk(&w, BS_REC_CHUNK_TARGET, words, sizeof words);

    s_header.regions_crc32 = regions_crc;
    chunk_begin(&w, BS_REC_CHUNK_SNAPSHOT, (uint32_t)sizeof s_header + ram_words() * 4u);
    chunk_data(&w, &s_header, sizeof s_header);
    bs_unpack_begin(&r, g_fl.cfg.store, g_fl.cfg.store_words, s->store_at, s->store_words);
    for (i = 0; i < HEADER_WORDS + FP_WORDS; ++i) {
        (void)bs_unpack_word(&r);
    }
    for (i = ram_words(); i != 0u;) {
        uint32_t block[32], n = i < 32u ? i : 32u;
        unpack_words(&r, block, n);
        chunk_data(&w, block, n * 4u);
        i -= n;
    }
    chunk_end(&w);

    words[0] = g_fl.mmio_end - s->mmio_start;
    words[1] = 0u; /* dropped */
    chunk_begin(&w, BS_REC_CHUNK_MMIO, 8u + words[0] * (uint32_t)sizeof(struct bs_mmio_event));
    chunk_data(&w, words, 8u);
    for (i = s->mmio_start; i != g_fl.mmio_end; ++i) {
        struct bs_mmio_event e = g_fl.cfg.mmio_ring[i & (g_fl.cfg.mmio_ring_count - 1u)];
        e.reserved[0] = 0u; /* the lap */
        e.reserved[1] = 0u;
        e.reserved[2] = 0u;
        chunk_data(&w, &e, sizeof e);
    }
    chunk_end(&w);

    words[0] = g_fl.irq_end - s->irq_start;
    words[1] = 0u;
    words[2] = (uint32_t)(uintptr_t)g_fl.cfg.stack_top;
    chunk_begin(&w, BS_REC_CHUNK_IRQS, 12u + words[0] * (uint32_t)sizeof(struct bs_irq_event));
    chunk_data(&w, words, 12u);
    for (i = s->irq_start; i != g_fl.irq_end; ++i) {
        /* Read counts from the recording's start. */
        struct bs_irq_event e = g_fl.cfg.irq_ring[i & (g_fl.cfg.irq_ring_count - 1u)];
        e.mmio_index -= s->mmio_start;
        e.exception &= 0x1FFu; /* without the lap */
        chunk_data(&w, &e, sizeof e);
    }
    chunk_end(&w);

    chunk_begin(&w, BS_REC_CHUNK_FPU, 2u * (uint32_t)sizeof(struct bs_fp_state));
    chunk_data(&w, &s_start_fp, sizeof s_start_fp);
    chunk_data(&w, &g_fl.fp_end, sizeof g_fl.fp_end);
    chunk_end(&w);
    words[0] = 0u; /* no DMA buffers */
    chunk(&w, BS_REC_CHUNK_DMA, words, 4u);
    if (g_fl.open != 0u) {
        /* No end state: replay runs until it needs a load that is not
         * recorded. */
        struct bs_record_end_state e = g_fl.end;
        e.region_count = BS_REC_END_OPEN;
        chunk(&w, BS_REC_CHUNK_END, &e, sizeof e);
    } else {
        chunk(&w, BS_REC_CHUNK_END, &g_fl.end, sizeof g_fl.end);
    }
    {
        uint32_t crc = w.file_crc;
        emit(&w, &crc, sizeof crc);
    }
    return w.bytes;
}
