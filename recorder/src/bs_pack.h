/*
 * Packed snapshots for the flight recorder (M9, internal). A word stream is
 * coded as tokens, each one word: bits 31-30 the kind, bits 29-0 a count n.
 *
 *   kind 0  n zero words
 *   kind 1  n literal words follow
 *   kind 2  one word follows: n copies of it
 *
 * Words go into a ring of store words. Before a word is written at a
 * position, room(position) must free it (the flight recorder evicts its
 * oldest segment there) or refuse, which fails the packing. Packing costs
 * a few instructions per word, and RAM is mostly zeros (.bss, free heap,
 * dead stack) or fill patterns (stack painting), which runs code well. See
 * docs/adr/0016-flight-recorder.md.
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef BS_PACK_H
#define BS_PACK_H

#include <stdint.h>

#define BS_PACK_ZEROS 0u
#define BS_PACK_LITERAL 1u
#define BS_PACK_RUN 2u
#define BS_PACK_MAX_COUNT 0x3FFFFFFFu

struct bs_pack_writer {
    uint32_t *store;
    uint32_t size;    /* store words */
    uint32_t at;      /* next position */
    uint32_t written; /* words of this item so far */
    /* Called before writing at a position the item has not used yet; 0
     * refuses. */
    int (*room)(uint32_t position);
    uint32_t failed;
    uint32_t literal_at; /* token of the open literal, if literal_n != 0 */
    uint32_t literal_n;
    uint32_t run_value; /* words seen but not written yet: run_n of them */
    uint32_t run_n;
};

/* Start an item at store[at]. */
void bs_pack_begin(struct bs_pack_writer *w, uint32_t *store, uint32_t size, uint32_t at,
                   int (*room)(uint32_t position));

void bs_pack_word(struct bs_pack_writer *w, uint32_t word);

/* Finish the item: its length in words, or 0 if it failed (no room). */
uint32_t bs_pack_end(struct bs_pack_writer *w);

struct bs_unpack_reader {
    const uint32_t *store;
    uint32_t size;
    uint32_t at;
    uint32_t left;  /* item words not read yet */
    uint32_t kind;  /* of the current token */
    uint32_t n;     /* words of it still to produce */
    uint32_t value;
    uint32_t failed; /* the item ended early or has a bad token */
};

/* Read an item of length words starting at store[at]. */
void bs_unpack_begin(struct bs_unpack_reader *r, const uint32_t *store, uint32_t size,
                     uint32_t at, uint32_t length);

/* The next word (0 with r->failed set once the item is used up). */
uint32_t bs_unpack_word(struct bs_unpack_reader *r);

/* CRC-32 of length store words from store[at], in ring order. */
uint32_t bs_pack_crc(const uint32_t *store, uint32_t size, uint32_t at, uint32_t length);

#endif /* BS_PACK_H */
