/*
 * Floating-point probe (M7). See fp_probe.h.
 *
 * SPDX-License-Identifier: MIT
 */
#include "fp_probe.h"

#define REG32(a) (*(volatile uint32_t *)(a))
#define CPACR 0xE000ED88u
#define ICSR 0xE000ED04u
#define SHCSR 0xE000ED24u
#define SHPR1 0xE000ED18u
#define SHPR3 0xE000ED20u
#define FPCCR 0xE000EF34u
#define FPDSCR 0xE000EF3Cu

/* Operands: zeros, infinities, a quiet and a signalling NaN with
 * payloads, the smallest denormal, the largest normal, 1, 1/3 (rounded
 * up), -2.5. */
static const uint32_t k_values[10] = {
    0x00000000u, 0x80000000u, 0x7F800000u, 0xFF800000u, 0x7FC00001u,
    0x7F800001u, 0x00000001u, 0x7F7FFFFFu, 0x3F800000u, 0x3EAAAAABu,
};

/* FPSCR controls: round to nearest; towards minus infinity with
 * flush-to-zero; towards plus infinity with default NaN; towards zero
 * with the alternative half-precision format. */
static const uint32_t k_modes[4] = {
    0x00000000u,
    (2u << 22) | (1u << 24),
    (1u << 22) | (1u << 25),
    (3u << 22) | (1u << 26),
};

typedef uint32_t (*fp_op)(uint32_t a, uint32_t b, uint32_t fpscr, uint32_t *fpscr_out);

/* One instruction on s0 (= a), s1 (= b), result in s2 (preset to 1/3 for
 * the accumulating forms), with FPSCR set first and read after. */
#define FP_CASE(name, body)                                                      \
    static uint32_t name(uint32_t a, uint32_t b, uint32_t fpscr, uint32_t *out) \
    {                                                                            \
        uint32_t r, f;                                                           \
        __asm__ volatile("vmsr fpscr, %[fi]\n\t"                                 \
                         "vmov s0, %[a]\n\t"                                     \
                         "vmov s1, %[b]\n\t"                                     \
                         "vmov s2, %[acc]\n\t" body "\n\t"                       \
                         "vmov %[r], s2\n\t"                                     \
                         "vmrs %[f], fpscr"                                      \
                         : [r] "=r"(r), [f] "=r"(f)                              \
                         : [a] "r"(a), [b] "r"(b), [fi] "r"(fpscr),              \
                           [acc] "r"(0x3EAAAAABu)                                \
                         : "s0", "s1", "s2", "memory");                          \
        *out = f;                                                                \
        return r;                                                                \
    }

FP_CASE(op_add, "vadd.f32 s2, s0, s1")
FP_CASE(op_mul, "vmul.f32 s2, s0, s1")
FP_CASE(op_div, "vdiv.f32 s2, s0, s1")
FP_CASE(op_fma, "vfma.f32 s2, s0, s1")
FP_CASE(op_sqrt, "vsqrt.f32 s2, s0")
FP_CASE(op_to_s32, "vcvt.s32.f32 s2, s0")
FP_CASE(op_to_s32r, "vcvtr.s32.f32 s2, s0")
FP_CASE(op_to_u32r, "vcvtr.u32.f32 s2, s0")
FP_CASE(op_from_s32, "vcvt.f32.s32 s2, s0")
FP_CASE(op_from_u32, "vcvt.f32.u32 s2, s0")
FP_CASE(op_to_f16, "vcvtb.f16.f32 s2, s0")
FP_CASE(op_from_f16, "vcvtt.f32.f16 s2, s0")
FP_CASE(op_to_fixed, "vmov.f32 s2, s0\n\tvcvt.s16.f32 s2, s2, #4")
FP_CASE(op_from_fixed, "vmov.f32 s2, s0\n\tvcvt.f32.s32 s2, s2, #16")

static void (*g_put)(const char *s);
static uint32_t g_lines;

static void put_hex(uint32_t v)
{
    static const char digits[] = "0123456789ABCDEF";
    char buf[10];
    int i;
    buf[0] = ' ';
    for (i = 0; i < 8; ++i) {
        buf[1 + i] = digits[(v >> (28 - 4 * i)) & 0xFu];
    }
    buf[9] = '\0';
    g_put(buf);
}

static void put_dec(uint32_t v)
{
    char buf[12];
    int i = 11;
    buf[i] = '\0';
    do {
        buf[--i] = (char)('0' + v % 10u);
        v /= 10u;
    } while (v != 0u);
    buf[--i] = ' ';
    g_put(&buf[i]);
}

static void line_fp(const char *op, uint32_t mode, uint32_t i, uint32_t j, uint32_t r, uint32_t f)
{
    g_put("FP ");
    g_put(op);
    put_dec(mode);
    put_dec(i);
    put_dec(j);
    put_hex(r);
    put_hex(f);
    g_put("\n");
    g_lines++;
}

static void line_x(const char *name, uint32_t v)
{
    g_put("FPX ");
    g_put(name);
    put_hex(v);
    g_put("\n");
    g_lines++;
}

struct named_op {
    const char *name;
    fp_op op;
};

/* PendSV for the exception cases: S0 and FPCCR as the handler sees them
 * on entry (before any FP instruction of its own). */
static volatile uint32_t g_handler_s0;
static volatile uint32_t g_handler_fpccr;
static volatile uint32_t g_handler_ran;

void PendSV_Handler(void) __attribute__((naked));
void PendSV_Handler(void)
{
    __asm__ volatile("ldr r0, =0xE000EF34\n\t"
                     "ldr r0, [r0]\n\t"
                     "ldr r1, =g_handler_fpccr\n\t"
                     "str r0, [r1]\n\t"
                     "vmov r0, s0\n\t" /* lazy preservation happens here */
                     "ldr r1, =g_handler_s0\n\t"
                     "str r0, [r1]\n\t"
                     "ldr r1, =g_handler_ran\n\t"
                     "mov r0, #1\n\t"
                     "str r0, [r1]\n\t"
                     "bx lr\n\t"
                     ".ltorg");
}

/* UsageFault for the faulting-instruction case: EXC_RETURN (bit 4 clear:
 * an extended frame) and CFSR, then return past the 32-bit instruction. */
static volatile uint32_t g_fault_exc_return;
static volatile uint32_t g_fault_cfsr;

void UsageFault_Handler(void) __attribute__((naked));
void UsageFault_Handler(void)
{
    __asm__ volatile("ldr r1, =g_fault_exc_return\n\t"
                     "str lr, [r1]\n\t"
                     "ldr r0, =0xE000ED28\n\t" /* CFSR: read, then clear */
                     "ldr r1, [r0]\n\t"
                     "str r1, [r0]\n\t"
                     "ldr r0, =g_fault_cfsr\n\t"
                     "str r1, [r0]\n\t"
                     "ldr r1, [sp, #24]\n\t" /* the stacked return address */
                     "adds r1, #4\n\t"
                     "str r1, [sp, #24]\n\t"
                     "bx lr\n\t"
                     ".ltorg");
}

static void pend_and_wait(void)
{
    g_handler_ran = 0u;
    REG32(ICSR) = 1u << 28; /* PENDSVSET */
    __asm__ volatile("dsb\n\tisb" ::: "memory");
    while (g_handler_ran == 0u) {
    }
}

static uint32_t read_fpscr(void)
{
    uint32_t f;
    __asm__ volatile("vmrs %0, fpscr" : "=r"(f));
    return f;
}

static void special_cases(void)
{
    uint32_t saved_fpccr = REG32(FPCCR), saved_fpdscr = REG32(FPDSCR);
    uint32_t saved_shcsr = REG32(SHCSR), saved_shpr1 = REG32(SHPR1), saved_shpr3 = REG32(SHPR3);
    uint32_t v, control, primask;

    /* A new floating-point context (ASPEN, FPCA clear): FPSCR from
     * FPDSCR. QEMU: all of FPSCR (0x00C00000); the pseudocode: bits 26:22
     * only (0xF0C0009F). */
    REG32(FPCCR) = (1u << 31) | (1u << 30);
    REG32(FPDSCR) = 3u << 22;
    __asm__ volatile("vmsr fpscr, %0" ::"r"(0xF000009Fu));
    __asm__ volatile("mrs %0, control" : "=r"(control));
    __asm__ volatile("msr control, %0\n\tisb" ::"r"(control & ~4u) : "memory");
    line_x("new-context-fpscr", read_fpscr());
    REG32(FPDSCR) = saved_fpdscr;

    /* Half precision with AHP: a NaN becomes a zero; QEMU keeps the sign
     * (0x8000 for this negative NaN). */
    __asm__ volatile("vmsr fpscr, %1\n\t"
                     "vmov s0, %2\n\t"
                     "vmov s2, %3\n\t"
                     "vcvtb.f16.f32 s2, s0\n\t"
                     "vmov %0, s2"
                     : "=r"(v)
                     : "r"(1u << 26), "r"(0xFFC00001u), "r"(0u)
                     : "s0", "s2");
    line_x("ahp-negative-nan", v);

    /* VMOV.32 between a core register and a scalar (D1 = S3:S2), which
     * the GNU assembler does not accept for FPv4-SP. */
    {
        uint32_t to_scalar, from_scalar;
        __asm__ volatile("vmov s2, %2\n\t"
                         "vmov s3, %3\n\t"
                         "mov r3, %4\n\t"
                         ".inst.w 0xee213b10\n\t" /* vmov.32 d1[1], r3 */
                         ".inst.w 0xee113b10\n\t" /* vmov.32 r3, d1[0] */
                         "vmov %0, s3\n\t"
                         "mov %1, r3"
                         : "=r"(to_scalar), "=r"(from_scalar)
                         : "r"(0xCAFEF00Du), "r"(0u), "r"(0x12345678u)
                         : "r3", "s2", "s3");
        line_x("vmov-to-scalar", to_scalar);     /* 12345678 */
        line_x("vmov-from-scalar", from_scalar); /* CAFEF00D */
    }

    /* VCVT from fixed point rounds to nearest, whatever FPSCR says:
     * 0x02000003 / 2 = 16777217.5 is 16777218 (0x4B800001) to nearest,
     * 16777216 (0x4B800000) towards zero. */
    __asm__ volatile("vmsr fpscr, %1\n\t"
                     "vmov s0, %2\n\t"
                     "vcvt.f32.s32 s0, s0, #1\n\t"
                     "vmov %0, s0"
                     : "=r"(v)
                     : "r"(3u << 22), "r"(0x02000003u)
                     : "s0");
    line_x("fixed-to-float-rounding", v);
    __asm__ volatile("vmsr fpscr, %0" ::"r"(0u));

    /* An exception with the FP context active, the frame stored at once
     * (LSPEN clear): S0 as the handler finds it. QEMU clears S0-S15
     * (0x00000000); the architecture leaves them UNKNOWN. */
    /* Exceptions must be taken (the caller may have PRIMASK set; it must
     * have stopped its interrupt sources). */
    __asm__ volatile("mrs %0, primask" : "=r"(primask));
    __asm__ volatile("cpsie i" ::: "memory");
    REG32(SHPR3) = (REG32(SHPR3) & ~0x00FF0000u) | (0xF0u << 16); /* PendSV lowest */
    REG32(FPCCR) = 1u << 31;
    __asm__ volatile("vmov s0, %0" ::"r"(0x3F800000u) : "s0"); /* FPCA = 1 */
    pend_and_wait();
    line_x("immediate-stacking-s0", g_handler_s0);

    /* The same with lazy stacking and the UsageFault enabled at a higher
     * priority: FPCCR at the handler's entry. QEMU sets UFRDY (bit 10),
     * an ARMv8-M bit; ARMv7-M has it reserved. */
    REG32(SHPR1) = (REG32(SHPR1) & ~0x00FF0000u) | (0x10u << 16); /* UsageFault */
    REG32(SHCSR) = 1u << 18; /* only USGFAULTENA: MMRDY and BFRDY clear */
    REG32(FPCCR) = (1u << 31) | (1u << 30);
    __asm__ volatile("vmov s0, %0" ::"r"(0x40000000u) : "s0");
    pend_and_wait();
    line_x("lazy-entry-fpccr", g_handler_fpccr);
    line_x("lazy-preserved-s0", g_handler_s0);

    /* An FP instruction that faults: an unaligned VLDR with no FP context
     * active (FPCA clear, ASPEN set). QEMU does the FP check, setting
     * FPCA, before the access faults, so the UsageFault's frame is an
     * extended one: EXC_RETURN 0xFFFFFFE9 (a basic frame: 0xFFFFFFF9). */
    REG32(FPCCR) = (1u << 31) | (1u << 30);
    __asm__ volatile("mrs %0, control" : "=r"(control));
    __asm__ volatile("msr control, %0\n\tisb" ::"r"(control & ~4u) : "memory");
    g_fault_exc_return = 0u;
    __asm__ volatile("mov r0, %0\n\t"
                     "vldr s0, [r0]\n\t" /* UsageFault (UNALIGNED) */
                     "nop" ::"r"((uint32_t)(uintptr_t)&g_fault_cfsr + 1u)
                     : "r0", "s0", "memory");
    line_x("faulting-vldr-exc-return", g_fault_exc_return);
    line_x("faulting-vldr-cfsr", g_fault_cfsr);

    REG32(SHCSR) = saved_shcsr;
    REG32(SHPR1) = saved_shpr1;
    REG32(SHPR3) = saved_shpr3;
    REG32(FPCCR) = saved_fpccr;
    __asm__ volatile("dsb\n\tisb" ::: "memory");
    __asm__ volatile("msr primask, %0" ::"r"(primask) : "memory");
}

uint32_t fp_probe_run(void (*put)(const char *s))
{
    static const struct named_op binary[] = {
        {"vadd", op_add}, {"vmul", op_mul}, {"vdiv", op_div}, {"vfma", op_fma},
    };
    static const struct named_op unary[] = {
        {"vsqrt", op_sqrt},         {"vcvt.s32", op_to_s32},     {"vcvtr.s32", op_to_s32r},
        {"vcvtr.u32", op_to_u32r},  {"vcvt.f32.s32", op_from_s32}, {"vcvt.f32.u32", op_from_u32},
        {"vcvtb.f16", op_to_f16},   {"vcvtt.f32", op_from_f16},  {"vcvt.s16x4", op_to_fixed},
        {"vcvt.f32x16", op_from_fixed},
    };
    uint32_t m, i, j, k, f, r;

    if (((REG32(CPACR) >> 20) & 3u) != 3u) {
        put("FPX fpu-disabled 00000000\n");
        return 1u;
    }
    g_put = put;
    g_lines = 0u;
    for (k = 0; k < sizeof binary / sizeof binary[0]; ++k) {
        for (m = 0; m < 3u; ++m) {
            for (i = 0; i < 10u; ++i) {
                for (j = 0; j < 10u; ++j) {
                    r = binary[k].op(k_values[i], k_values[j], k_modes[m], &f);
                    line_fp(binary[k].name, m, i, j, r, f);
                }
            }
        }
    }
    for (k = 0; k < sizeof unary / sizeof unary[0]; ++k) {
        for (m = 0; m < 4u; ++m) {
            for (i = 0; i < 10u; ++i) {
                /* Half-precision sources: the operand's top half. */
                r = unary[k].op(k_values[i], 0u, k_modes[m], &f);
                line_fp(unary[k].name, m, i, 0u, r, f);
            }
        }
    }
    special_cases();
    __asm__ volatile("vmsr fpscr, %0" ::"r"(0u));
    return g_lines;
}
