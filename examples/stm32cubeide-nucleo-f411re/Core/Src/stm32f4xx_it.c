/*
 * Interrupt handlers of the Backstep CubeIDE example, as CubeMX generates
 * them. Backstep needs no change here: while recording, its copy of the
 * vector table sends MemManage and HardFault to the MPU trap and every
 * other interrupt through its recording stub to these handlers.
 *
 * SPDX-License-Identifier: MIT
 */
#include "main.h"
#include "stm32f4xx_it.h"

extern TIM_HandleTypeDef htim2;
extern UART_HandleTypeDef huart2;

void NMI_Handler(void)
{
    while (1) {
    }
}

void HardFault_Handler(void)
{
    while (1) {
    }
}

void MemManage_Handler(void)
{
    while (1) {
    }
}

void BusFault_Handler(void)
{
    while (1) {
    }
}

void UsageFault_Handler(void)
{
    while (1) {
    }
}

void SVC_Handler(void)
{
}

void DebugMon_Handler(void)
{
}

void PendSV_Handler(void)
{
}

void SysTick_Handler(void)
{
    HAL_IncTick();
}

void TIM2_IRQHandler(void)
{
    HAL_TIM_IRQHandler(&htim2);
}

void USART2_IRQHandler(void)
{
    HAL_UART_IRQHandler(&huart2);
}
