/*
 * Packed snapshots for the flight recorder (M9). See bs_pack.h.
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "bs_pack.h"

#include <stddef.h>

#include "backstep.h"

static uint32_t token(uint32_t kind, uint32_t n)
{
    return (kind << 30) | n;
}

/* Write one word at the next position; on no room the item fails and
 * nothing more is written. */
static uint32_t put(struct bs_pack_writer *w, uint32_t word)
{
    uint32_t at = w->at;
    if (w->failed != 0u || w->written == w->size || w->room(at) == 0) {
        w->failed = 1u;
        return at;
    }
    w->store[at] = word;
    w->at = at + 1u == w->size ? 0u : at + 1u;
    w->written++;
    return at;
}

static void close_literal(struct bs_pack_writer *w)
{
    if (w->literal_n != 0u && w->failed == 0u) {
        w->store[w->literal_at] = token(BS_PACK_LITERAL, w->literal_n);
    }
    w->literal_n = 0u;
}

static void literal(struct bs_pack_writer *w, uint32_t word)
{
    if (w->literal_n == BS_PACK_MAX_COUNT) {
        close_literal(w);
    }
    if (w->literal_n == 0u) {
        w->literal_at = put(w, 0u); /* patched by close_literal() */
    }
    (void)put(w, word);
    w->literal_n++;
}

/* Emit the pending run: as a token when that is shorter, else as
 * literal words. */
static void flush_run(struct bs_pack_writer *w)
{
    uint32_t n = w->run_n, v = w->run_value;
    if (n == 0u) {
        return;
    }
    w->run_n = 0u;
    if (n >= (v == 0u ? 2u : 3u)) {
        close_literal(w);
        (void)put(w, token(v == 0u ? BS_PACK_ZEROS : BS_PACK_RUN, n));
        if (v != 0u) {
            (void)put(w, v);
        }
        return;
    }
    while (n-- != 0u) {
        literal(w, v);
    }
}

void bs_pack_begin(struct bs_pack_writer *w, uint32_t *store, uint32_t size, uint32_t at,
                   int (*room)(uint32_t position))
{
    w->store = store;
    w->size = size;
    w->at = at;
    w->written = 0u;
    w->room = room;
    w->failed = size == 0u || at >= size;
    w->literal_at = 0u;
    w->literal_n = 0u;
    w->run_value = 0u;
    w->run_n = 0u;
}

void bs_pack_word(struct bs_pack_writer *w, uint32_t word)
{
    if (w->run_n != 0u && word == w->run_value && w->run_n != BS_PACK_MAX_COUNT) {
        w->run_n++;
        return;
    }
    flush_run(w);
    w->run_value = word;
    w->run_n = 1u;
}

uint32_t bs_pack_end(struct bs_pack_writer *w)
{
    flush_run(w);
    close_literal(w);
    return w->failed != 0u ? 0u : w->written;
}

static uint32_t take(struct bs_unpack_reader *r)
{
    uint32_t v;
    if (r->left == 0u) {
        r->failed = 1u;
        return 0u;
    }
    v = r->store[r->at];
    r->at = r->at + 1u == r->size ? 0u : r->at + 1u;
    r->left--;
    return v;
}

void bs_unpack_begin(struct bs_unpack_reader *r, const uint32_t *store, uint32_t size,
                     uint32_t at, uint32_t length)
{
    r->store = store;
    r->size = size;
    r->at = at;
    r->left = length;
    r->kind = 0u;
    r->n = 0u;
    r->value = 0u;
    r->failed = size == 0u || at >= size || length > size;
    if (r->failed != 0u) {
        r->left = 0u;
    }
}

uint32_t bs_unpack_word(struct bs_unpack_reader *r)
{
    while (r->n == 0u) {
        uint32_t t;
        if (r->failed != 0u) {
            return 0u;
        }
        t = take(r);
        if (r->failed != 0u) {
            return 0u;
        }
        r->kind = t >> 30;
        r->n = t & BS_PACK_MAX_COUNT;
        if (r->kind == 3u) {
            r->failed = 1u;
            return 0u;
        }
        if (r->kind == BS_PACK_RUN) {
            r->value = take(r);
        }
    }
    r->n--;
    switch (r->kind) {
    case BS_PACK_ZEROS: return 0u;
    case BS_PACK_RUN: return r->value;
    default: return take(r);
    }
}

uint32_t bs_pack_crc(const uint32_t *store, uint32_t size, uint32_t at, uint32_t length)
{
    uint32_t crc = 0u;
    if (size == 0u || at >= size || length > size) {
        return 0u;
    }
    while (length != 0u) {
        uint32_t piece = size - at < length ? size - at : length;
        crc = bs_crc32_update(crc, &store[at], (size_t)piece * 4u);
        length -= piece;
        at = 0u;
    }
    return crc;
}
