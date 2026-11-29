/*
 * STM32 HAL support (M7): include this at the end of your
 * stm32f4xx_hal_conf.h (in a STM32CubeIDE project: Core/Inc), after
 * everything else:
 *
 *   #include "backstep_hal.h"
 *
 * The HAL's UART driver changes control registers with the CMSIS macros
 * ATOMIC_SET_BIT, ATOMIC_CLEAR_BIT and ATOMIC_MODIFY_REG (and their
 * 16-bit forms), which use LDREX/STREX. While recording, every
 * peripheral access is trapped (docs/adr/0003-peripheral-read-capture.md),
 * and the trap does not emulate exclusives: the exception that a trap is
 * clears the exclusive monitor, so a STREX after an emulated LDREX could
 * never succeed, and the macro would retry forever. The trap stops the
 * core at the LDREX instead. This header redefines the macros as the
 * same read-modify-write with interrupts masked, which is as atomic on a
 * single core and which the trap emulates. It changes nothing else, and
 * nothing when you are not recording.
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef BACKSTEP_HAL_H
#define BACKSTEP_HAL_H

#include <stdint.h>

static inline uint32_t bs_hal_mask(void)
{
    uint32_t primask;
    __asm__ volatile("mrs %0, primask\n\tcpsid i" : "=r"(primask)::"memory");
    return primask;
}

static inline void bs_hal_unmask(uint32_t primask)
{
    __asm__ volatile("msr primask, %0" ::"r"(primask) : "memory");
}

#undef ATOMIC_SET_BIT
#undef ATOMIC_CLEAR_BIT
#undef ATOMIC_MODIFY_REG
#undef ATOMIC_SETH_BIT
#undef ATOMIC_CLEARH_BIT
#undef ATOMIC_MODIFYH_REG

#define BS_HAL_ATOMIC(type, REG, CLEAR, SET)                                       \
    do {                                                                          \
        uint32_t bs_hal_primask_ = bs_hal_mask();                                 \
        *(volatile type *)&(REG) =                                                \
            (type)((*(volatile type *)&(REG) & (type) ~(type)(CLEAR)) | (type)(SET)); \
        bs_hal_unmask(bs_hal_primask_);                                           \
    } while (0)

#define ATOMIC_SET_BIT(REG, BIT) BS_HAL_ATOMIC(uint32_t, REG, 0u, BIT)
#define ATOMIC_CLEAR_BIT(REG, BIT) BS_HAL_ATOMIC(uint32_t, REG, BIT, 0u)
#define ATOMIC_MODIFY_REG(REG, CLEARMSK, SETMASK) BS_HAL_ATOMIC(uint32_t, REG, CLEARMSK, SETMASK)
#define ATOMIC_SETH_BIT(REG, BIT) BS_HAL_ATOMIC(uint16_t, REG, 0u, BIT)
#define ATOMIC_CLEARH_BIT(REG, BIT) BS_HAL_ATOMIC(uint16_t, REG, BIT, 0u)
#define ATOMIC_MODIFYH_REG(REG, CLEARMSK, SETMASK) BS_HAL_ATOMIC(uint16_t, REG, CLEARMSK, SETMASK)

#endif /* BACKSTEP_HAL_H */
