/*
 * M9: the flight recorder on the NUCLEO-F411RE (record_irq_hw.c built with
 * BS_TEST_FLIGHT). Included by record_irq_hw.c, whose interrupt sources and
 * work it runs. The test crosses two resets; g_phase (in BS_NOINIT memory)
 * says where it is:
 *
 *   start      measure a checkpoint and a trapped load (DWT cycles; that
 *              recording is discarded); record FLIGHT_INTERRUPTS
 *              interrupts with a checkpoint every 4 rounds, so the rings
 *              wrap; bs_flight_stop(); reset from software
 *   phase 1    send that recording (BSREC RUN 1); record again, with the
 *              independent watchdog (IWDG, 100 ms) started and never fed
 *   phase 2    the watchdog reset the chip mid-run: send the recording,
 *              which has an open end (BSREC RUN 2), and the reset cause
 *
 * QEMU's STM32F405 has no IWDG model: if no reset comes within a second,
 * the TIM4 handler resets the core itself ("WATCHDOG FALLBACK"; on the
 * board that fails the test).
 *
 * SPDX-License-Identifier: MIT
 */

#define RCC_CSR NT_REG32(0x40023874u)
#define RCC_CSR_RMVF (1u << 24)
#define RCC_CSR_IWDGRSTF (1u << 29)
#define RCC_CSR_SFTRSTF (1u << 28)
#define IWDG_KR NT_REG32(0x40003000u)
#define IWDG_PR NT_REG32(0x40003004u)
#define IWDG_RLR NT_REG32(0x40003008u)
#define DEMCR NT_REG32(0xE000EDFCu)
#define DWT_CTRL NT_REG32(0xE0001000u)
#define DWT_CYCCNT NT_REG32(0xE0001004u)
#define SCB_AIRCR NT_REG32(0xE000ED0Cu)
#define TIMER_HZ 16000000u /* HSI */

static void reset_core(void) __attribute__((noreturn));
static void reset_core(void)
{
    SCB_AIRCR = 0x05FA0004u; /* SYSRESETREQ */
    for (;;) {
    }
}

static void feed_watchdog(void)
{
    IWDG_KR = 0xAAAAu; /* harmless while it is not running */
}

/* As test_finish(), but the IWDG may still run after the reset it caused
 * (only a power cycle surely stops it): keep it fed, so the board stays
 * at the result instead of starting the test again. */
static void finish_fed(void) __attribute__((noreturn));
static void finish_fed(void)
{
    test_puts(qt_failures == 0 ? "RESULT PASS\n" : "RESULT FAIL\n");
    for (;;) {
        feed_watchdog();
    }
}

/* The TIM4 handler, every time: on QEMU (no IWDG) end the watchdog run
 * after a second. Reads only .bss (the snapshots have it). */
static void watchdog_fallback(void)
{
    if (g_watchdog_run != 0u && TIM(TIM2, T_CNT) - g_watchdog_t0 > TIMER_HZ) {
        test_puts("WATCHDOG FALLBACK: no IWDG reset after 1 s, resetting from software\n");
        reset_core();
    }
}

static void flight_status(void)
{
    const struct bs_flight_status *st = bs_flight_status();
    test_puts("flight: checkpoints ");
    test_put_u32(st->checkpoints);
    test_puts(" segments ");
    test_put_u32(st->segments);
    test_puts(" evicted ");
    test_put_u32(st->evicted);
    test_puts(" overflows ");
    test_put_u32(st->overflows);
    test_puts(" failed ");
    test_put_u32(st->failed_snapshots);
    test_puts(" snapshot ");
    test_put_u32(st->last_raw_bytes);
    test_puts(" packed ");
    test_put_u32(st->last_packed_bytes);
    test_puts(" loads ");
    test_put_u32(st->loads);
    test_puts(" interrupts ");
    test_put_u32(st->interrupts);
    test_puts("\n");
}

static void hex_and_feed(const void *data, uint32_t len, void *ctx)
{
    feed_watchdog();
    dump_hex(data, len, ctx);
}

static void crc_and_feed(const void *data, uint32_t len, void *ctx)
{
    feed_watchdog();
    crc_piece(data, len, ctx);
}

/* Send the recording saved before the reset; 0 if there is none. */
static uint32_t send_flight(uint32_t run)
{
    uint32_t crc = 0u, column = 0u, bytes = 0u;
    test_puts("BSREC RUN ");
    test_put_u32(run);
    test_puts("\n");
    if (bs_flight_saved()) {
        flight_status();
        bytes = bs_flight_write(crc_and_feed, &crc);
    }
    if (bytes == 0u) {
        test_puts("BSREC NONE no recording survived the reset\n");
        return 0u;
    }
    test_puts("BSREC BEGIN ");
    test_put_u32(bytes);
    test_puts("\n");
    (void)bs_flight_write(hex_and_feed, &column);
    if (column != 0u) {
        test_putc('\n');
    }
    test_puts("BSREC END ");
    test_put_hex(crc);
    test_puts("\n");
    bs_flight_discard();
    return bytes;
}

static void flight_config(struct bs_flight_config *cfg)
{
    cfg->target_id = BS_TARGET_NUCLEO_F411RE;
    cfg->image_start = &__backstep_image_start;
    cfg->image_end = &__backstep_image_end;
    cfg->ram_start = &_sdata;
    cfg->ram_end = &_ebss;
    cfg->stack_top = &_estack;
    cfg->stack_bottom = (const void *)((uintptr_t)&_estack - 4096u);
    cfg->mmio_ring = g_mmio_ring;
    cfg->mmio_ring_count = FLIGHT_MMIO;
    cfg->irq_ring = g_irq_ring;
    cfg->irq_ring_count = FLIGHT_IRQS;
    cfg->store = g_store;
    cfg->store_words = FLIGHT_STORE;
}

static uint32_t ring_full_all(uint32_t loads)
{
    (void)loads;
    return FLIGHT_MMIO;
}

/* 1000 loads of TIM2's counter, in cycles. */
static uint32_t cycles_of_loads(void)
{
    uint32_t i, t0 = DWT_CYCCNT;
    volatile uint32_t sink = 0u;
    for (i = 0; i < 1000u; ++i) {
        sink += TIM(TIM2, T_CNT);
    }
    (void)sink;
    return DWT_CYCCNT - t0;
}

/* The costs, with the DWT cycle counter (0 on QEMU, which lacks it). Its
 * reads cannot be replayed, so this recording is discarded. */
static void measure(void)
{
    struct bs_flight_config cfg;
    uint32_t plain, trapped, ring, worst = 0u, i;

    DEMCR |= 1u << 24; /* TRCENA */
    DWT_CYCCNT = 0u;
    DWT_CTRL |= 1u;
    plain = cycles_of_loads();
    (void)bs_mmio_trap_enable(g_log, sizeof g_log / sizeof g_log[0]);
    trapped = cycles_of_loads();
    bs_mmio_trap_disable();
    (void)bs_mmio_trap_enable_ring(g_mmio_ring, FLIGHT_MMIO, FLIGHT_MMIO, ring_full_all);
    ring = cycles_of_loads();
    bs_mmio_trap_disable();
    test_puts("MEASURE flight_cycles_per_1000_loads untrapped=");
    test_put_u32(plain);
    test_puts(" log=");
    test_put_u32(trapped);
    test_puts(" ring=");
    test_put_u32(ring);
    test_puts("\n");

    flight_config(&cfg);
    if (bs_flight_start(&cfg) != 0) {
        test_check(0, "flight recorder started");
        test_finish();
    }
    for (i = 0; i < 8u; ++i) {
        uint32_t t0 = DWT_CYCCNT;
        bs_flight_checkpoint();
        if (DWT_CYCCNT - t0 > worst) {
            worst = DWT_CYCCNT - t0;
        }
    }
    bs_flight_stop();
    test_puts("MEASURE flight_checkpoint_cycles max=");
    test_put_u32(worst);
    test_puts(" ram_bytes=");
    test_put_u32(bs_flight_status()->last_raw_bytes);
    test_puts(" packed=");
    test_put_u32(bs_flight_status()->last_packed_bytes);
    test_puts("\n");
    bs_flight_discard();
}

/* One stretch under the flight recorder, until FLIGHT_INTERRUPTS
 * interrupts (or, in the watchdog run, until the reset). */
static void flight_run(int watchdog)
{
    struct bs_flight_config cfg;
    uint32_t round = 0u;

    g_rng = (TIM(TIM2, T_CNT) ^ 0x9E3779B1u) | 1u;
    g_interrupts = 0u;
    g_watchdog_run = (uint32_t)watchdog;
    g_watchdog_t0 = TIM(TIM2, T_CNT);
    flight_config(&cfg);
    __asm__ volatile("cpsid i" ::: "memory");
    timers_start();
    __asm__ volatile("cpsie i" ::: "memory");
    if (bs_flight_start(&cfg) != 0) {
        test_check(0, "flight recorder started");
        test_finish();
    }
    if (watchdog) {
        IWDG_KR = 0x5555u; /* unlock */
        IWDG_PR = 0u;      /* LSI (32 kHz) / 4 */
        IWDG_RLR = 800u;   /* 100 ms */
        IWDG_KR = 0xCCCCu; /* start; never fed from here */
    }
    /* ---- recorded, the last stretch kept ---- */
    while (watchdog || g_interrupts < FLIGHT_INTERRUPTS) {
        round_of_work(round++);
        if ((round & 3u) == 0u) {
            bs_flight_checkpoint();
        }
    }
    bs_flight_stop();
    /* ---- not recorded ---- */
    timers_stop();
}

/* A fault would end the recording here (none is expected). */
void bs_mmio_trap_fatal(uint32_t pc, uint32_t reason)
{
    bs_flight_stop();
    test_puts("crash at ");
    test_put_hex(pc);
    test_puts(" reason ");
    test_put_u32(reason);
    test_puts("\n");
    test_check(0, "no fault");
    test_finish();
    for (;;) {
    }
}

int main(void)
{
    uint32_t csr;

    feed_watchdog(); /* it may still run after the reset it caused */
    board_init();
    csr = RCC_CSR;
    RCC_CSR |= RCC_CSR_RMVF;
    if (g_phase_magic == PHASE_MAGIC && g_phase == PHASE_STOP) {
        g_phase = PHASE_WATCHDOG;
        test_puts("BOOT after the stop and a software reset, RCC_CSR ");
        test_put_hex(csr);
        test_puts("\n");
        test_check(send_flight(1u) != 0u, "the stopped recording survived the reset");
        test_puts("watchdog run: the IWDG resets the chip in 100 ms\n");
        flight_run(1);
        test_check(0, "the watchdog run ended");
        test_finish();
    }
    if (g_phase_magic == PHASE_MAGIC && g_phase == PHASE_WATCHDOG) {
        g_phase_magic = 0u;
        test_puts("BOOT after the watchdog run, RCC_CSR ");
        test_put_hex(csr);
        test_puts((csr & RCC_CSR_IWDGRSTF) != 0u ? " IWDG RESET yes\n" : " IWDG RESET no\n");
        test_check(send_flight(2u) != 0u, "the watchdog run's recording was recovered");
        test_puts("PASS flight recorder test complete\n");
        finish_fed();
    }
    /* A fresh start (power-on, the RESET button, a new image). */
    if (bs_flight_saved()) {
        bs_flight_discard(); /* from an earlier, interrupted test */
    }
    test_puts("BACKSTEP-M9 NUCLEO-F411RE flight recorder test\n");
    measure();
    flight_run(0);
    flight_status();
    test_check(bs_flight_saved(), "a recording saved");
    g_phase = PHASE_STOP;
    g_phase_magic = PHASE_MAGIC;
    test_puts("resetting\n");
    reset_core();
}
