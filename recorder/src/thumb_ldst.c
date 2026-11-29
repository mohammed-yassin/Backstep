/*
 * Thumb / Thumb-2 load/store decoder. See thumb_ldst.h.
 *
 * Encodings follow the ARMv7-M Architecture Reference Manual (DDI 0403),
 * section A5.2 (16-bit), A5.3.5 (load/store multiple), A5.3.6 (load/store
 * dual) and A5.3.7-A5.3.10 (32-bit load/store single).
 *
 * SPDX-License-Identifier: MIT
 */
#include "bs_no_fpu.h"
#include "thumb_ldst.h"

#define REG_SP 13u
#define REG_PC 15u

static void set_imm(struct bs_ldst *o, uint8_t length, uint8_t is_load,
                    uint8_t size, uint8_t sign, uint8_t rt, uint8_t rn,
                    int32_t imm, uint8_t mode)
{
    o->length = length;
    o->is_load = is_load;
    o->size = size;
    o->sign_extend = sign;
    o->rt = rt;
    o->rn = rn;
    o->rm = 0;
    o->shift = 0;
    o->offset_is_register = 0;
    o->mode = mode;
    o->imm = imm;
    o->count = 1;
    o->rt2 = 0;
    o->writeback = 0;
    o->reglist = 0;
    o->wb_offset = 0;
}

static unsigned popcount16(uint32_t v)
{
    unsigned n = 0;
    for (; v != 0u; v &= v - 1u) {
        n++;
    }
    return n;
}

/* LDM/STM with the registers of list (none may be SP or PC). */
static enum bs_ldst_status set_multiple(struct bs_ldst *o, uint8_t length,
                                        uint8_t is_load, uint8_t rn,
                                        uint32_t list, int decrement,
                                        int writeback)
{
    unsigned n = popcount16(list);
    if (n == 0u || (list & ((1u << REG_SP) | (1u << REG_PC))) != 0u) {
        return BS_LDST_UNSUPPORTED; /* UNPREDICTABLE, or a branch (POP PC) */
    }
    if (writeback && (list & (1u << rn)) != 0u) {
        return BS_LDST_UNSUPPORTED; /* UNPREDICTABLE / UNKNOWN value */
    }
    set_imm(o, length, is_load, 4, 0, 0, rn,
            decrement ? -4 * (int32_t)n : 0, BS_ADDR_MULTIPLE);
    o->count = (uint8_t)n;
    o->reglist = (uint16_t)list;
    o->writeback = (uint8_t)(writeback != 0);
    o->wb_offset = decrement ? -4 * (int32_t)n : 4 * (int32_t)n;
    return BS_LDST_OK;
}

static enum bs_ldst_status decode16(uint16_t hw, struct bs_ldst *o)
{
    uint8_t rt = (uint8_t)(hw & 7u);
    uint8_t rn = (uint8_t)((hw >> 3) & 7u);
    uint8_t imm5 = (uint8_t)((hw >> 6) & 0x1Fu);

    switch (hw >> 11) {
    case 0x0Cu: /* 01100 STR  Rt,[Rn,#imm5*4] */
    case 0x0Du: /* 01101 LDR */
        set_imm(o, 2, (uint8_t)((hw >> 11) & 1u), 4, 0, rt, rn,
                (int32_t)imm5 * 4, BS_ADDR_OFFSET);
        return BS_LDST_OK;
    case 0x0Eu: /* 01110 STRB Rt,[Rn,#imm5] */
    case 0x0Fu: /* 01111 LDRB */
        set_imm(o, 2, (uint8_t)((hw >> 11) & 1u), 1, 0, rt, rn,
                (int32_t)imm5, BS_ADDR_OFFSET);
        return BS_LDST_OK;
    case 0x10u: /* 10000 STRH Rt,[Rn,#imm5*2] */
    case 0x11u: /* 10001 LDRH */
        set_imm(o, 2, (uint8_t)((hw >> 11) & 1u), 2, 0, rt, rn,
                (int32_t)imm5 * 2, BS_ADDR_OFFSET);
        return BS_LDST_OK;
    case 0x0Au: /* 0101 opB Rm Rn Rt: register offset */
    case 0x0Bu: {
        static const uint8_t k_load[8] = {0, 0, 0, 1, 1, 1, 1, 1};
        static const uint8_t k_size[8] = {4, 2, 1, 1, 4, 2, 1, 2};
        static const uint8_t k_sign[8] = {0, 0, 0, 1, 0, 0, 0, 1};
        unsigned opb = (hw >> 9) & 7u;
        set_imm(o, 2, k_load[opb], k_size[opb], k_sign[opb], rt, rn, 0,
                BS_ADDR_OFFSET);
        o->offset_is_register = 1;
        o->rm = (uint8_t)((hw >> 6) & 7u);
        return BS_LDST_OK;
    }
    case 0x09u: /* 01001 LDR literal: PC-relative, never a peripheral */
    case 0x12u: /* 10010 STR  Rt,[SP,#imm8*4] */
    case 0x13u: /* 10011 LDR  Rt,[SP,#imm8*4] */
        return BS_LDST_PC_OR_SP;
    case 0x18u: /* 11000 STM Rn!, {list}: always writeback */
    case 0x19u: { /* 11001 LDM Rn{!}, {list}: writeback unless Rn listed */
        uint8_t base = (uint8_t)((hw >> 8) & 7u);
        uint32_t list = hw & 0xFFu;
        uint8_t load = (uint8_t)((hw >> 11) & 1u);
        if (!load && (list & (1u << base)) != 0u) {
            return BS_LDST_UNSUPPORTED; /* stores an UNKNOWN or old value */
        }
        return set_multiple(o, 2, load, base, list, 0,
                            !load || (list & (1u << base)) == 0u);
    }
    default:
        return BS_LDST_NOT_LDST;
    }
}

static enum bs_ldst_status decode32(uint16_t hw1, uint16_t hw2,
                                    struct bs_ldst *o)
{
    uint8_t rn = (uint8_t)(hw1 & 0xFu);
    uint8_t rt = (uint8_t)(hw2 >> 12);
    uint8_t sign = (uint8_t)((hw1 >> 8) & 1u);
    uint8_t is_load = (uint8_t)((hw1 >> 4) & 1u);
    unsigned size_bits = (hw1 >> 5) & 3u;

    if ((hw1 & 0xFE40u) == 0xE800u) {
        /* 1110 100x x0xx: LDM/STM (op 01: increment after; 10: decrement
         * before), else RFE/SRS (not in ARMv7-M). */
        unsigned op = (hw1 >> 7) & 3u;
        int writeback = (hw1 >> 5) & 1u;
        if (op != 1u && op != 2u) {
            return BS_LDST_NOT_LDST;
        }
        if (rn == REG_SP) {
            return BS_LDST_PC_OR_SP; /* PUSH, POP and other stack forms */
        }
        if (rn == REG_PC || (hw2 & 0x2000u) != 0u || popcount16(hw2) < 2u) {
            return BS_LDST_UNSUPPORTED; /* UNPREDICTABLE */
        }
        return set_multiple(o, 4, is_load, rn, hw2, op == 2u, writeback);
    }
    if ((hw1 & 0xFE40u) == 0xE840u) {
        /* 1110 100P U1WL: LDRD/STRD immediate if P or W, else LDREX/STREX
         * and TBB/TBH (P = W = 0), which are never emulated. */
        unsigned p = (hw1 >> 8) & 1u;
        unsigned u = (hw1 >> 7) & 1u;
        unsigned w = (hw1 >> 5) & 1u;
        uint8_t rt2 = (uint8_t)((hw2 >> 8) & 0xFu);
        int32_t imm = (int32_t)(hw2 & 0xFFu) * 4;
        if (!p && !w) {
            return BS_LDST_UNSUPPORTED;
        }
        if (rn == REG_PC) {
            return BS_LDST_PC_OR_SP; /* literal */
        }
        if (rn == REG_SP) {
            return BS_LDST_PC_OR_SP;
        }
        if (rt == REG_SP || rt == REG_PC || rt2 == REG_SP || rt2 == REG_PC ||
            (is_load && rt == rt2) || (w && (rn == rt || rn == rt2))) {
            return BS_LDST_UNSUPPORTED; /* UNPREDICTABLE */
        }
        set_imm(o, 4, is_load, 4, 0, rt, rn, u ? imm : -imm,
                p ? (w ? BS_ADDR_PRE_INDEX : BS_ADDR_OFFSET)
                  : BS_ADDR_POST_INDEX);
        o->count = 2;
        o->rt2 = rt2;
        return BS_LDST_OK;
    }
    if ((hw1 & 0xFE00u) == 0xE800u) {
        return BS_LDST_UNSUPPORTED; /* not reached: both forms above */
    }
    if ((hw1 & 0xFE00u) != 0xF800u) {
        /* Not "load/store single data item" (1111 100x). */
        return BS_LDST_NOT_LDST;
    }
    if (size_bits == 3u || (sign && !is_load) || (sign && size_bits == 2u)) {
        return BS_LDST_NOT_LDST; /* undefined / other instruction class */
    }
    if (rn == REG_PC) {
        return BS_LDST_PC_OR_SP; /* literal load */
    }
    if (rt == REG_PC && is_load && size_bits != 2u) {
        return BS_LDST_NOT_LDST; /* PLD / PLI memory hints */
    }
    if (rt == REG_PC || rt == REG_SP || rn == REG_SP) {
        return BS_LDST_PC_OR_SP;
    }

    set_imm(o, 4, is_load, (uint8_t)(1u << size_bits), sign, rt, rn, 0,
            BS_ADDR_OFFSET);

    if (hw1 & 0x0080u) {
        /* T3-style: [Rn, #imm12], positive offset, no writeback. */
        o->imm = (int32_t)(hw2 & 0x0FFFu);
        return BS_LDST_OK;
    }
    if ((hw2 & 0x0FC0u) == 0x0000u) {
        /* Register offset: [Rn, Rm, LSL #imm2]. */
        uint8_t rm = (uint8_t)(hw2 & 0xFu);
        if (rm == REG_SP || rm == REG_PC) {
            return BS_LDST_UNSUPPORTED; /* UNPREDICTABLE */
        }
        o->offset_is_register = 1;
        o->rm = rm;
        o->shift = (uint8_t)((hw2 >> 4) & 3u);
        o->imm = 0;
        return BS_LDST_OK;
    }
    if (hw2 & 0x0800u) {
        /* 1PUW imm8 forms (including 1110 = unprivileged LDRT/STRT). */
        unsigned p = (hw2 >> 10) & 1u;
        unsigned u = (hw2 >> 9) & 1u;
        unsigned w = (hw2 >> 8) & 1u;
        int32_t imm8 = (int32_t)(hw2 & 0xFFu);
        o->imm = u ? imm8 : -imm8;
        if (p && !w) {
            o->mode = BS_ADDR_OFFSET;
        } else if (p && w) {
            o->mode = BS_ADDR_PRE_INDEX;
        } else if (!p && w) {
            o->mode = BS_ADDR_POST_INDEX;
        } else {
            return BS_LDST_NOT_LDST; /* P=0, W=0 is undefined */
        }
        if (o->mode != BS_ADDR_OFFSET && rn == rt) {
            return BS_LDST_UNSUPPORTED; /* UNPREDICTABLE writeback */
        }
        return BS_LDST_OK;
    }
    return BS_LDST_NOT_LDST;
}

enum bs_ldst_status bs_decode_ldst(uint16_t hw1, uint16_t hw2,
                                   struct bs_ldst *out)
{
    if (bs_thumb_is_32bit(hw1)) {
        return decode32(hw1, hw2, out);
    }
    return decode16(hw1, out);
}

void bs_ldst_address(const struct bs_ldst *insn, uint32_t rn_value,
                     uint32_t rm_value, uint32_t *address, uint32_t *new_rn)
{
    uint32_t offset = insn->offset_is_register
                          ? (rm_value << insn->shift)
                          : (uint32_t)insn->imm;
    uint32_t offset_addr = rn_value + offset;

    switch (insn->mode) {
    case BS_ADDR_MULTIPLE:
        *address = offset_addr;
        *new_rn = insn->writeback ? rn_value + (uint32_t)insn->wb_offset : rn_value;
        break;
    case BS_ADDR_PRE_INDEX:
        *address = offset_addr;
        *new_rn = offset_addr;
        break;
    case BS_ADDR_POST_INDEX:
        *address = rn_value;
        *new_rn = offset_addr;
        break;
    default:
        *address = offset_addr;
        *new_rn = rn_value;
        break;
    }
}

uint32_t bs_xpsr_it_advance(uint32_t xpsr)
{
    /* ITSTATE[7:0] = xPSR[15:10] : xPSR[26:25] */
    uint32_t it = ((xpsr >> 8) & 0xFCu) | ((xpsr >> 25) & 0x3u);

    if ((it & 0x7u) == 0u) {
        it = 0u;
    } else {
        it = (it & 0xE0u) | ((it << 1) & 0x1Fu);
    }
    xpsr &= ~((0x3Fu << 10) | (0x3u << 25));
    xpsr |= ((it & 0xFCu) << 8) | ((it & 0x3u) << 25);
    return xpsr;
}
