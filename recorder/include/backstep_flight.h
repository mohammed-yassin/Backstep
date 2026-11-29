/*
 * Backstep flight recorder (EXPERIMENTAL, milestone M9): record all the
 * time, in a fixed amount of RAM, and keep the last stretch of execution
 * that fits, so that a fault, an assertion or a reset can be replayed
 * afterwards.
 *
 *   bs_flight_start(&cfg);       // the first checkpoint
 *   for (;;) {
 *       ...work...
 *       bs_flight_checkpoint();  // periodically, from the main loop or a task
 *   }
 *   ...on a fault or an assertion:
 *   bs_flight_stop();            // the end of the recording
 *   bs_flight_write(put, ctx);   // now, or after a reset:
 *
 *   if (bs_flight_saved()) {     // after the reset, early in main()
 *       bs_flight_write(put, ctx);
 *       bs_flight_discard();
 *   }
 *
 * Each checkpoint takes a snapshot of the program's RAM, packed (zero
 * stretches and fill patterns are runs), into a ring, the store; the
 * peripheral loads and interrupts recorded since go into two rings of
 * events. A snapshot and the events after it form a segment. When a ring
 * is full, the oldest segment is dropped. The recording written is the
 * oldest segment's snapshot and every event since, an ordinary recording
 * (docs/adr/0008-recording-format.md) that `backstep replay` and the other
 * tools read. See docs/adr/0016-flight-recorder.md.
 *
 * The rings, the store and the recorder's state are in the .noinit_backstep
 * section (BS_NOINIT), which the startup code does not clear: a recording
 * survives a reset (not a power cycle). One that bs_flight_stop() finished
 * has its end state; one a reset interrupted (a watchdog, the reset pin)
 * ends at its last complete event, found after the restart, and has an
 * open end (format version 5: replay checks no end state). CRCs check
 * both before they are written.
 *
 * Rules, beyond those of backstep_record.h: call bs_flight_checkpoint()
 * from thread mode (from an interrupt handler it does nothing), on a stack
 * with BS_FLIGHT_SCRATCH_BYTES free below it; the program must not read the
 * recorder's state (bs_flight_status()) while recording; no DMA buffers
 * (bs_flight_start() refuses them, for now).
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef BACKSTEP_FLIGHT_H
#define BACKSTEP_FLIGHT_H

#include <stdint.h>

#include "backstep_irq.h"
#include "backstep_mmio.h"
#include "backstep_record.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Memory that survives a reset: the rings and the store go here too. */
#if defined(__arm__)
#define BS_NOINIT __attribute__((section(".noinit_backstep")))
#else
#define BS_NOINIT
#endif

/* Segments kept at most. */
#define BS_FLIGHT_SEGMENTS 16u

/* Dead stack below the caller's SP that bs_flight_checkpoint() uses and
 * zeroes before it returns (the snapshot code runs there). */
#define BS_FLIGHT_SCRATCH_BYTES 1280u

struct bs_flight_config {
    uint32_t target_id;
    /* As in struct bs_record_config. */
    const void *image_start;
    const void *image_end;
    const void *ram_start;
    const void *ram_end;
    const void *stack_bottom;
    const void *stack_top;
    /* The rings: a power of two of events each, in BS_NOINIT memory. */
    struct bs_mmio_event *mmio_ring;
    uint32_t mmio_ring_count;
    struct bs_irq_event *irq_ring;
    uint32_t irq_ring_count;
    /* The packed snapshots, in BS_NOINIT memory. */
    uint32_t *store;
    uint32_t store_words;
};

struct bs_flight_status {
    uint32_t checkpoints;       /* snapshots attempted */
    uint32_t segments;          /* segments kept now */
    uint32_t evicted;           /* oldest segments dropped for room */
    uint32_t overflows;         /* segments whose events filled a ring alone (history restarted) */
    uint32_t failed_snapshots;  /* snapshots that did not fit the store */
    uint32_t last_raw_bytes;    /* the last snapshot, before packing */
    uint32_t last_packed_bytes; /* and after */
    uint32_t loads;             /* peripheral loads in the recording (after the stop) */
    uint32_t interrupts;        /* interrupts in the recording (after the stop) */
};

/*
 * Start recording, with a first checkpoint. Returns 0, -1 if the core has
 * no MPU, the configuration is unusable (ring counts not powers of two,
 * RAM or stack not word aligned, an empty store) or DMA buffers are
 * registered. The recording may start where this returns.
 */
int bs_flight_start(const struct bs_flight_config *cfg);

/* Take a snapshot: a new segment starts here. Interrupts are masked
 * inside; the time taken grows with the RAM (ADR 0016). */
void bs_flight_checkpoint(void);

/* End the recording here (from anywhere, a fault handler included).
 * Replay stops at this point and checks the state. */
void bs_flight_stop(void);

/* 1 if a recording is in memory, intact, from this firmware: one that
 * bs_flight_stop() finished, or one a reset interrupted, which this call
 * finishes (with an open end). Call it after a restart, before
 * bs_flight_start(). */
int bs_flight_saved(void);

/* Emit the recording (as bs_record_write()). Returns its size in bytes,
 * or 0 if there is none or it does not check out. */
uint32_t bs_flight_write(void (*put)(const void *data, uint32_t len, void *ctx), void *ctx);

/* Forget the saved recording. */
void bs_flight_discard(void);

/* The counters; read them after bs_flight_stop(). */
const struct bs_flight_status *bs_flight_status(void);

/* Called by bs_flight_checkpoint(); not for direct use. */
void bs_flight_checkpoint_c(void);

#ifdef __cplusplus
}
#endif

#endif /* BACKSTEP_FLIGHT_H */
