/*
 * Backstep recording (EXPERIMENTAL, milestone M3): record a stretch of a
 * program's execution so that `backstep replay` can re-run it exactly on
 * the PC.
 *
 *   bs_record_begin(&cfg);   // snapshot + start capturing peripheral reads
 *   ...code to record...     // polling code; interrupts are M4
 *   bs_record_end();         // capture the end state, stop capturing
 *   bs_record_write(put, ctx); // emit the recording file (after the end)
 *
 * A recording holds the starting-state snapshot (ADR 0005), every
 * peripheral load in order (ADR 0003), and the end state (registers and a
 * RAM checksum) that replay must reproduce. The file format is described in
 * docs/adr/0008-recording-format.md.
 *
 * Rules for the recorded code: interrupts must enter through BS_IRQ_STUB
 * (backstep_irq.h) so their positions are recorded; no MPU use (the capture
 * owns it); nothing between bs_record_begin() returning and bs_record_end()
 * may read Backstep's own memory (.backstep section). Software-pended
 * exceptions (PendSV) and SVC are reproduced by replay itself and need no
 * stub. Interrupts are masked inside bs_record_begin/end so that every
 * recorded interrupt lies between the two.
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef BACKSTEP_RECORD_H
#define BACKSTEP_RECORD_H

#include <stdint.h>

#include "backstep_irq.h"
#include "backstep_mmio.h"
#include "backstep_snapshot.h"

#ifdef __cplusplus
extern "C" {
#endif

#define BS_REC_MAGIC 0x43525342u /* "BSRC" little-endian */
#define BS_REC_VERSION 4u /* 2: IRQS (M4); 3: FPUS (M7); 4: DMAR (M7) */
/* 5 (M9): the same chunks; a recording that a reset ended has an open end:
 * its END chunk's region count is BS_REC_END_OPEN (no end state). Only
 * such recordings are written as version 5. */
#define BS_REC_VERSION_OPEN 5u
#define BS_REC_END_OPEN 0xFFFFFFFFu

/* Chunk types: four ASCII characters, little-endian. */
#define BS_REC_CHUNK_TARGET 0x44544754u /* "TGTD" */
#define BS_REC_CHUNK_SNAPSHOT 0x50414E53u /* "SNAP" */
#define BS_REC_CHUNK_MMIO 0x4F494D4Du   /* "MMIO" */
#define BS_REC_CHUNK_IRQS 0x53515249u   /* "IRQS" */
#define BS_REC_CHUNK_FPU 0x53555046u    /* "FPUS": FP state at start and end */
#define BS_REC_CHUNK_DMA 0x52414D44u    /* "DMAR": the DMA buffers */
#define BS_REC_CHUNK_END 0x20444E45u    /* "END " */

/* Target identifiers (the replay tool's memory map and core options). */
#define BS_TARGET_QEMU_MPS2_AN386 1u
#define BS_TARGET_NUCLEO_F411RE 2u

struct bs_record_config {
    uint32_t target_id;
    /* Firmware image in flash (vector table to the end of the .data
     * initialisers); its CRC-32 identifies the build. */
    const void *image_start;
    const void *image_end;
    /* The program's static RAM ([_sdata, _ebss)) and its stack area. The
     * whole stack area, dead part included, goes into the snapshot. */
    const void *ram_start;
    const void *ram_end;
    const void *stack_bottom;
    const void *stack_top;
    /* Working memory, in the .backstep section. */
    struct bs_mmio_event *log;
    uint32_t log_capacity;
    uint8_t *ram_buffer; /* copy of the RAM at the snapshot */
    uint32_t ram_buffer_capacity;
    /* Interrupt positions (ADR 0004): one event per interrupt entered
     * through a BS_IRQ_STUB. May be 0 for programs without interrupts. */
    struct bs_irq_event *irq_log;
    uint32_t irq_capacity;
};

/* Payload of the "END " chunk. Field order is part of the file format. */
struct bs_record_end_state {
    struct bs_cpu_state cpu; /* at the entry of the final bs_snapshot_take */
    uint32_t ram_crc32;      /* CRC-32 of the regions below, in order */
    uint32_t region_count;
    struct bs_region regions[2];
};

/*
 * DMA buffers (M7). Register every buffer a DMA controller writes during
 * the recording, before bs_record_begin(): the CPU's loads from it are
 * then recorded like peripheral loads (the MPU traps them), and replay
 * reads them from the recording. Up to BS_DMA_REGIONS_MAX buffers, each a
 * power of two of at least 32 bytes, aligned to its size:
 *
 *   static uint8_t rx[256] BS_DMA_BUFFER(256);
 *   bs_record_dma_buffer(rx, sizeof rx);
 *
 * Every CPU access to the buffer costs a trap while recording. The
 * buffer's bytes do not count in the end-of-recording RAM checksum (the
 * recorder and replay take them as zeros), as the DMA controller may
 * still write them. Returns 0, or -1 (registering nothing) if the buffer
 * is not aligned or sized as required or the table is full. Registered
 * buffers stay registered for later recordings.
 */
#define BS_DMA_BUFFER(size) __attribute__((aligned(size)))
int bs_record_dma_buffer(const void *buffer, uint32_t size);

/* Forget every registered DMA buffer. */
void bs_record_dma_clear(void);

/* The number of registered DMA buffers. */
uint32_t bs_record_dma_count(void);

/*
 * Start recording: capture peripheral loads, then take the snapshot.
 * Returns 0 when recording (and when replayed), -1 if the core has no MPU.
 * The recording starts where this function returns.
 */
int bs_record_begin(const struct bs_record_config *cfg);

/* End the recording. Replay stops at this point and checks the state.
 * Interrupts are masked inside, and the caller's PRIMASK is back on
 * return. */
void bs_record_end(void);

/*
 * Emit the recording file by calling put() with consecutive pieces.
 * Returns the number of bytes, or 0 if the recording is unusable (no
 * begin/end, the RAM copy or the log overflowed).
 */
uint32_t bs_record_write(void (*put)(const void *data, uint32_t len, void *ctx), void *ctx);

#ifdef __cplusplus
}
#endif

#endif /* BACKSTEP_RECORD_H */
