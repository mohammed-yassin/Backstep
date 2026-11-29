/*
 * Resuming a machine from a snapshot (EXPERIMENTAL), for the tests that
 * prove snapshots complete. See backstep_snapshot.h. In a file of its own
 * so that images that do not use it do not keep its 524-byte header
 * buffer (the linker keeps or drops a file's .backstep as one piece).
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "backstep.h"
#include "backstep_snapshot.h"

#define REG32(a) (*(volatile uint32_t *)(a))

struct bs_snapshot_header bs_resume_header BS_STATE;

void bs_snapshot_restore_scs(const struct bs_snapshot_header *hdr);
__attribute__((noreturn)) void bs_snapshot_jump(const struct bs_cpu_state *cpu);

void bs_snapshot_restore_scs(const struct bs_snapshot_header *hdr)
{
    const struct bs_scs_state *s = &hdr->scs;
    uint32_t i;
    uint32_t mpu_regions = (REG32(0xE000ED90u) >> 8) & 0xFFu;

    REG32(0xE000ED08u) = s->vtor;
    REG32(0xE000ED0Cu) = 0x05FA0000u | (s->aircr & 0x0700u); /* PRIGROUP */
    REG32(0xE000ED14u) = s->ccr;
    REG32(0xE000ED18u) = s->shpr[0];
    REG32(0xE000ED1Cu) = s->shpr[1];
    REG32(0xE000ED20u) = s->shpr[2];
    REG32(0xE000ED24u) = s->shcsr & 0x00070000u; /* fault handler enables */
    for (i = 0; i < 240u; ++i) {
        *(volatile uint8_t *)(0xE000E400u + i) = s->nvic_ipr[i];
    }
    for (i = 0; i < 8u; ++i) {
        REG32(0xE000E180u + 4u * i) = 0xFFFFFFFFu; /* disable all, then */
        REG32(0xE000E100u + 4u * i) = s->nvic_iser[i]; /* enable saved */
    }
    REG32(0xE000ED94u) = 0u;
    for (i = 0; i < 8u && i < mpu_regions; ++i) {
        REG32(0xE000ED98u) = i;
        REG32(0xE000ED9Cu) = s->mpu_rbar[i] & ~0x1Fu;
        REG32(0xE000EDA0u) = s->mpu_rasr[i];
    }
    REG32(0xE000ED94u) = s->mpu_ctrl;
    REG32(0xE000ED88u) = s->cpacr;
    REG32(0xE000E014u) = s->syst_rvr;
    REG32(0xE000E018u) = 0u;
    REG32(0xE000E010u) = s->syst_csr & 0x7u;
    __asm__ volatile("dsb\n\tisb" ::: "memory");
}

/* Load r4-r11, special registers, SP and LR from cpu, then branch to the
 * resume PC with r0 = 1. Offsets follow struct bs_cpu_state. */
__attribute__((naked, noreturn)) void bs_snapshot_jump(const struct bs_cpu_state *cpu)
{
    (void)cpu;
    __asm__ volatile(
        "cpsid i\n\t"
        "ldr r1, [r0, #72]\n\t"   /* psp */
        "msr psp, r1\n\t"
        "ldr r1, [r0, #80]\n\t"   /* basepri */
        "msr basepri, r1\n\t"
        "ldr r1, [r0, #84]\n\t"   /* faultmask */
        "msr faultmask, r1\n\t"
        "ldr r1, [r0, #64]\n\t"   /* xpsr: restore the flags (APSR) */
        "msr apsr_nzcvq, r1\n\t"
        "ldr r1, [r0, #52]\n\t"   /* sp */
        "mov sp, r1\n\t"
        "ldr lr, [r0, #56]\n\t"
        "ldr r12, [r0, #60]\n\t"  /* pc */
        "orr r12, r12, #1\n\t"    /* Thumb state */
        "ldr r2, [r0, #76]\n\t"   /* primask */
        "add r1, r0, #16\n\t"
        "ldmia r1, {r4-r11}\n\t"
        "mov r0, #1\n\t"
        "msr primask, r2\n\t"     /* last: interrupts as at the snapshot */
        "bx r12\n\t");
}

void bs_snapshot_resume(const struct bs_snapshot_header *hdr)
{
    bs_snapshot_restore_scs(hdr);
    bs_snapshot_jump(&hdr->cpu);
}
