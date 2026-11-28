/*
 * The floating-point probe (common/fp_probe.c) on QEMU mps2-an386 and on
 * the emulator (M7).
 *
 * Runs the probe, collecting its lines in RAM, and writes them to the
 * host file fp_probe.txt with semihosting (no UART: the emulator's trace
 * runner has no peripherals). scripts/fp-probe-test.py runs this image on
 * both and compares the files with each other and with
 * firmware/common/fp_probe_expected.txt; the NUCLEO-F411RE image
 * record_irq_hw_fp.elf prints the same lines on the board.
 *
 * SPDX-License-Identifier: MIT
 */
#include <stdint.h>

#include "fp_probe.h"
#include "semihost.h"

static char g_out[96 * 1024];
static uint32_t g_len;
static uint32_t g_overflow;

static void put(const char *s)
{
    while (*s != '\0') {
        if (g_len < sizeof g_out) {
            g_out[g_len++] = *s;
        } else {
            g_overflow = 1u;
        }
        s++;
    }
}

int main(void)
{
    static const char name[] = "fp_probe.txt";
    uint32_t lines = fp_probe_run(put);
    int ok = g_overflow == 0u && lines > 1u &&
             semihost_write_file(name, sizeof name - 1u, g_out, g_len) == 0;
    semihost_exit(ok);
    return 0;
}
