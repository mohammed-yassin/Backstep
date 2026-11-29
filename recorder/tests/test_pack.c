/*
 * Host unit tests for the flight recorder's snapshot packing
 * (src/bs_pack.c): round trips of random word streams, in a ring that
 * wraps, with refused room, and corrupted items.
 *
 * SPDX-License-Identifier: MIT
 */
#include <stdio.h>
#include <string.h>

#include "../src/bs_pack.h"
#include "backstep.h"

static int g_checks;
static int g_failures;

#define EXPECT(cond, msg)                                                    \
    do {                                                                     \
        g_checks++;                                                          \
        if (!(cond)) {                                                       \
            g_failures++;                                                    \
            printf("FAIL %s:%d: %s\n", __FILE__, __LINE__, msg);             \
        }                                                                    \
    } while (0)

#define STORE_WORDS 4096u
static uint32_t g_store[STORE_WORDS];
static uint32_t g_input[3000];
static uint32_t g_rng = 12345u;
static uint32_t g_refuse_at = 0xFFFFFFFFu; /* room() refuses this position */
static uint32_t g_room_calls;

static uint32_t next_random(void)
{
    g_rng ^= g_rng << 13;
    g_rng ^= g_rng >> 17;
    g_rng ^= g_rng << 5;
    return g_rng;
}

static int room(uint32_t position)
{
    g_room_calls++;
    return position != g_refuse_at;
}

/* A stream like RAM: zero stretches, fill patterns, small counters,
 * pointers, random data. */
static uint32_t make_input(uint32_t n, uint32_t style)
{
    uint32_t i = 0;
    while (i < n) {
        uint32_t len = 1u + next_random() % (style == 0u ? 3u : 60u);
        uint32_t kind = next_random() % 5u, v = next_random();
        while (len-- != 0u && i < n) {
            switch (kind) {
            case 0: g_input[i] = 0u; break;
            case 1: g_input[i] = 0xA5A5A5A5u; break;
            case 2: g_input[i] = v & 0xFFu; break;
            case 3: g_input[i] = 0x20000000u + ((v + i * 4u) & 0xFFFu); break;
            default: g_input[i] = next_random(); break;
            }
            ++i;
        }
    }
    return n;
}

static uint32_t pack(uint32_t at, uint32_t n)
{
    struct bs_pack_writer w;
    uint32_t i;
    bs_pack_begin(&w, g_store, STORE_WORDS, at, room);
    for (i = 0; i < n; ++i) {
        bs_pack_word(&w, g_input[i]);
    }
    return bs_pack_end(&w);
}

static int unpacks_to_input(uint32_t at, uint32_t length, uint32_t n)
{
    struct bs_unpack_reader r;
    uint32_t i;
    bs_unpack_begin(&r, g_store, STORE_WORDS, at, length);
    for (i = 0; i < n; ++i) {
        if (bs_unpack_word(&r) != g_input[i] || r.failed != 0u) {
            return 0;
        }
    }
    return r.left == 0u && r.n == 0u;
}

static void test_round_trips(void)
{
    uint32_t t, worst = 0;
    for (t = 0; t < 400u; ++t) {
        uint32_t n = 1u + next_random() % 3000u;
        uint32_t at = next_random() % STORE_WORDS; /* wraps often */
        uint32_t len;
        make_input(n, t & 1u);
        len = pack(at, n);
        EXPECT(len != 0u, "packed");
        EXPECT(unpacks_to_input(at, len, n), "unpacks to the input");
        if (len > n + n / 2u + 1u) {
            worst = len;
        }
    }
    EXPECT(worst == 0u, "literal-heavy input grows by at most half");
}

static void test_ratios(void)
{
    uint32_t i, len;
    for (i = 0; i < 2000u; ++i) {
        g_input[i] = 0u;
    }
    len = pack(10u, 2000u);
    EXPECT(len == 1u, "2000 zero words pack into one token");
    EXPECT(unpacks_to_input(10u, len, 2000u), "zeros unpack");
    for (i = 0; i < 2000u; ++i) {
        g_input[i] = 0xA5A5A5A5u;
    }
    len = pack(STORE_WORDS - 1u, 2000u); /* the run's value wraps */
    EXPECT(len == 2u, "a fill pattern packs into a token and its value");
    EXPECT(unpacks_to_input(STORE_WORDS - 1u, len, 2000u), "the fill unpacks");
    for (i = 0; i < 2000u; ++i) {
        g_input[i] = i + 1u; /* no runs at all */
    }
    len = pack(0u, 2000u);
    EXPECT(len == 2001u, "literals cost one token per run of literals");
    g_input[0] = 7u;
    g_input[1] = 0u;
    g_input[2] = 7u;
    len = pack(0u, 3u);
    EXPECT(len == 4u && unpacks_to_input(0u, len, 3u), "a single zero stays literal");
}

static void test_no_room(void)
{
    uint32_t len;
    make_input(2000u, 1u);
    g_refuse_at = 1500u;
    len = pack(1000u, 2000u);
    EXPECT(len == 0u, "refused room fails the item");
    g_refuse_at = 0xFFFFFFFFu;
    g_room_calls = 0u;
    len = pack(1000u, 2000u);
    EXPECT(len != 0u && g_room_calls == len, "room() asked once per word written");
    {
        /* An item longer than the whole store fails instead of eating
         * itself. */
        uint32_t i;
        struct bs_pack_writer w;
        bs_pack_begin(&w, g_store, 64u, 3u, room);
        for (i = 0; i < 200u; ++i) {
            bs_pack_word(&w, i * 7u + 1u);
        }
        EXPECT(bs_pack_end(&w) == 0u, "an item larger than the store fails");
    }
}

static void test_corruption(void)
{
    struct bs_unpack_reader r;
    uint32_t len, i, crc;
    make_input(800u, 1u);
    len = pack(100u, 800u);
    crc = bs_pack_crc(g_store, STORE_WORDS, 100u, len);
    EXPECT(crc == bs_crc32(&g_store[100], len * 4u), "the ring CRC equals the flat CRC");
    EXPECT(bs_pack_crc(g_store, 64u, 60u, 8u) ==
               bs_crc32_update(bs_crc32(&g_store[60], 16u), &g_store[0], 16u),
           "the ring CRC follows the wrap");
    /* Cut short: the reader notices. */
    bs_unpack_begin(&r, g_store, STORE_WORDS, 100u, len - 1u);
    for (i = 0; i < 800u; ++i) {
        (void)bs_unpack_word(&r);
    }
    EXPECT(r.failed != 0u, "a truncated item fails");
    /* A bad token kind. */
    g_store[100] = 0xC0000001u;
    bs_unpack_begin(&r, g_store, STORE_WORDS, 100u, len);
    (void)bs_unpack_word(&r);
    EXPECT(r.failed != 0u, "token kind 3 fails");
    bs_unpack_begin(&r, g_store, STORE_WORDS, STORE_WORDS, 4u);
    EXPECT(r.failed != 0u, "a start outside the store fails");
}

int main(void)
{
    test_round_trips();
    test_ratios();
    test_no_room();
    test_corruption();
    printf("%s test_pack: %d checks, %d failures\n", g_failures ? "FAIL" : "PASS", g_checks,
           g_failures);
    return g_failures ? 1 : 0;
}
