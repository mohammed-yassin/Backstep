/*
 * Floating-point probe (M7): runs edge cases through the FPU and prints
 * one line per case, so a board's results can be compared with the
 * emulator's. QEMU produces the reference, firmware/common/
 * fp_probe_expected.txt; scripts/fp-probe-test.py checks in CI that QEMU
 * and the emulator both give it. See docs/HARDWARE_VERIFICATION.md.
 *
 * Lines:
 *   FP <op> <mode> <i> <j> <result> <fpscr>   arithmetic and conversions
 *   FPX <name> <value>                        behaviours the architecture
 *                                             leaves open (QEMU's choices)
 *
 * Needs a hard-float build and the FPU enabled; uses PendSV and the
 * UsageFault (it defines PendSV_Handler and UsageFault_Handler), so the
 * caller's interrupt sources must be stopped; it clears PRIMASK while it
 * takes those exceptions and changes FPCCR, FPDSCR, SHCSR and SHPR,
 * restoring them all.
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef FP_PROBE_H
#define FP_PROBE_H

#include <stdint.h>

/* Run every case, printing each line with put (no newline handling
 * needed: each string passed ends with "\n" where a line ends). Returns
 * the number of lines. */
uint32_t fp_probe_run(void (*put)(const char *s));

#endif /* FP_PROBE_H */
