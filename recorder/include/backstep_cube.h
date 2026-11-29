/*
 * Backstep in an STM32CubeIDE project (M7): recording with a few lines of
 * setup. See docs/CUBEIDE.md.
 *
 *   #include "backstep_cube.h"          (main.c, USER CODE Includes)
 *   bs_cube_record_start();             (where the recording starts)
 *   bs_cube_record_stop();              (where it ends)
 *   bs_cube_send_uart(&huart2);         (afterwards: send it as hex)
 *
 * plus one line in the linker script (the .backstep section) and one in
 * stm32f4xx_hal_conf.h (#include "backstep_hal.h").
 *
 * bs_cube_record_start() does what the lower-level API leaves to the
 * program:
 *   - the recorder's configuration, from the symbols every CubeIDE linker
 *     script defines (_sdata, _ebss, _sidata, _edata, _estack) and static
 *     buffers in .backstep sized by the macros below;
 *   - a copy of the vector table in RAM (VTOR moved there) in which
 *     MemManage and HardFault go to the MPU trap and SysTick and every
 *     device interrupt enter through one recording stub
 *     (BS_IRQ_DISPATCH) before the handler CubeIDE generated. Nothing in
 *     stm32f4xx_it.c changes. NMI, the other faults, SVC and PendSV keep
 *     their handlers (replay reproduces SVC and PendSV itself).
 *
 * The recording covers the program's static RAM and the top
 * BS_CUBE_STACK_BYTES of the stack. Memory from malloc() is not in it:
 * code recorded must not read heap memory written before the recording
 * started.
 *
 * SPDX-License-Identifier: MIT
 */
#ifndef BACKSTEP_CUBE_H
#define BACKSTEP_CUBE_H

#include <stdint.h>

#include "backstep_record.h"

#ifdef __cplusplus
extern "C" {
#endif

/* Sizes of the recorder's buffers (all in .backstep). Define them on the
 * compiler's command line (-D) to change them. */
#ifndef BS_CUBE_LOG_EVENTS
#define BS_CUBE_LOG_EVENTS 1024u /* peripheral and DMA loads, 16 bytes each */
#endif
#ifndef BS_CUBE_IRQ_EVENTS
#define BS_CUBE_IRQ_EVENTS 256u /* interrupts, 84 bytes each */
#endif
#ifndef BS_CUBE_STACK_BYTES
#define BS_CUBE_STACK_BYTES 4096u /* stack recorded (from the top) */
#endif
#ifndef BS_CUBE_RAM_BYTES
#define BS_CUBE_RAM_BYTES 16384u /* copy of static RAM and that stack */
#endif
/* Vector table entries copied (16 + device interrupts): 128 covers every
 * STM32F4. */
#ifndef BS_CUBE_VECTORS
#define BS_CUBE_VECTORS 128u
#endif
/* Recording target (backstep_record.h). */
#ifndef BS_CUBE_TARGET
#define BS_CUBE_TARGET BS_TARGET_NUCLEO_F411RE
#endif

/* Start recording. Returns 0 when recording (and when replayed), -1 if it
 * could not start (no MPU, or the RAM copy is too small: raise
 * BS_CUBE_RAM_BYTES). Call from thread mode with the HAL initialised. */
int bs_cube_record_start(void);

/* End the recording. */
void bs_cube_record_stop(void);

/* Send the recording as text with put(text, length, ctx):
 *
 *   BSREC BEGIN <bytes>
 *   <64 hex digits per line>
 *   BSREC END <CRC-32 of the file>
 *
 * (`backstep import <capture>` turns it back into a file), or
 * "BSREC NONE ..." with the reason. Returns the recording's size
 * in bytes, 0 if it is unusable (a log overflowed). */
uint32_t bs_cube_send(void (*put)(const char *text, uint32_t length, void *ctx), void *ctx);

#ifdef HAL_UART_MODULE_ENABLED
/* The same through a HAL UART (blocking). Include this header after the
 * HAL (main.h) for it. */
static inline void bs_cube_uart_put_(const char *text, uint32_t length, void *huart)
{
    (void)HAL_UART_Transmit((UART_HandleTypeDef *)huart, (uint8_t *)(uintptr_t)text,
                            (uint16_t)length, HAL_MAX_DELAY);
}
#define bs_cube_send_uart(huart) bs_cube_send(bs_cube_uart_put_, (void *)(huart))
#endif

#ifdef __cplusplus
}
#endif

#endif /* BACKSTEP_CUBE_H */
