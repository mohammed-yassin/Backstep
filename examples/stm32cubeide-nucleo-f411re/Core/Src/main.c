/*
 * Backstep in an STM32CubeIDE project: an example for the NUCLEO-F411RE,
 * laid out as CubeMX generates a project (Core/Inc, Core/Src, the
 * startup file, the linker script), built hard-float as CubeIDE builds.
 *
 * The program uses the STM32 HAL as generated code does: HAL_Init, the
 * clock tree, GPIO (LD2), USART2 (the ST-LINK virtual COM port, with
 * interrupt-driven reception armed), TIM2 with its update interrupt and
 * HAL_TIM_PeriodElapsedCallback, HAL_Delay on SysTick, and floating
 * point in the main code and the timer callback. It records RUNS short
 * runs and sends each over USART2, for scripts/hil/m7_cube_nucleo_f411re.py
 * to replay with `backstep replay`.
 *
 * The Backstep lines are marked "Backstep" (see docs/CUBEIDE.md):
 *   main.c                  #include "backstep_cube.h", start, stop, send
 *   stm32f4xx_hal_conf.h    #include "backstep_hal.h"
 *   STM32F411RETX_FLASH.ld  the .backstep section
 *
 * SPDX-License-Identifier: MIT
 */
#include "main.h"

/* USER CODE BEGIN Includes */
#include "backstep_cube.h" /* Backstep */
/* USER CODE END Includes */

#define RUNS 5u

TIM_HandleTypeDef htim2;
UART_HandleTypeDef huart2;

static volatile uint32_t g_ticks;
static volatile float g_phase;
static float g_filter;
static uint8_t g_rx;
static uint32_t g_hash = 0x811C9DC5u;

void SystemClock_Config(void);
static void MX_GPIO_Init(void);
static void MX_USART2_UART_Init(void);
static void MX_TIM2_Init(void);

static void print(const char *s)
{
    uint16_t n = 0;
    while (s[n] != '\0') {
        n++;
    }
    (void)HAL_UART_Transmit(&huart2, (uint8_t *)(uintptr_t)s, n, HAL_MAX_DELAY);
}

static void print_u32(uint32_t v)
{
    char buf[11];
    int i = 10;
    buf[i] = '\0';
    do {
        buf[--i] = (char)('0' + v % 10u);
        v /= 10u;
    } while (v != 0u);
    print(&buf[i]);
}

static void fold(uint32_t v)
{
    g_hash = (g_hash ^ v) * 0x01000193u;
}

void HAL_TIM_PeriodElapsedCallback(TIM_HandleTypeDef *htim)
{
    if (htim->Instance == TIM2) {
        g_ticks++;
        g_phase = g_phase * 0.75f + 0.25f; /* FP in a handler: lazy stacking */
    }
}

void HAL_UART_RxCpltCallback(UART_HandleTypeDef *huart)
{
    if (huart->Instance == USART2) {
        fold(g_rx);
        (void)HAL_UART_Receive_IT(&huart2, &g_rx, 1); /* ATOMIC_SET_BIT */
    }
}

/* What is recorded: typical HAL code. */
static void work(uint32_t run)
{
    uint32_t i;
    for (i = 0; i < 8u + run; ++i) {
        uint32_t count = __HAL_TIM_GET_COUNTER(&htim2);
        HAL_Delay(1);
        g_filter = g_filter * 0.9f + (float)(count & 0xFFFFu) * 0.1f;
        fold(count ^ HAL_GetTick());
        HAL_GPIO_TogglePin(LD2_GPIO_Port, LD2_Pin);
        fold((uint32_t)HAL_GPIO_ReadPin(LD2_GPIO_Port, LD2_Pin));
    }
    fold((uint32_t)(int32_t)(g_filter * 16.0f));
    fold(g_ticks ^ (uint32_t)(int32_t)(g_phase * 1000.0f));
    (void)HAL_UART_AbortReceive_IT(&huart2); /* ATOMIC_CLEAR_BIT */
    (void)HAL_UART_Receive_IT(&huart2, &g_rx, 1);
}

int main(void)
{
    uint32_t run, sent = 0u;

    HAL_Init();
    SystemClock_Config();
    MX_GPIO_Init();
    MX_USART2_UART_Init();
    MX_TIM2_Init();
    print("BACKSTEP-M7 NUCLEO-F411RE STM32CubeIDE HAL example\n");
    (void)HAL_TIM_Base_Start_IT(&htim2);
    (void)HAL_UART_Receive_IT(&huart2, &g_rx, 1);

    for (run = 1u; run <= RUNS; ++run) {
        /* USER CODE BEGIN 2 */
        if (bs_cube_record_start() != 0) { /* Backstep */
            Error_Handler();
        }
        /* USER CODE END 2 */
        work(run);
        /* USER CODE BEGIN 3 */
        bs_cube_record_stop(); /* Backstep */
        /* USER CODE END 3 */
        print("BSREC RUN ");
        print_u32(run);
        print("\n");
        sent += bs_cube_send_uart(&huart2) != 0u; /* Backstep */
    }
    print(sent == RUNS ? "PASS every run recorded\nRESULT PASS\n"
                       : "FAIL every run recorded\nRESULT FAIL\n");
    while (1) {
    }
}

/* HSI at 16 MHz, no PLL: the same on the board and on QEMU's STM32F405,
 * which does not model the RCC. */
void SystemClock_Config(void)
{
    RCC_OscInitTypeDef osc = {0};
    RCC_ClkInitTypeDef clk = {0};

    __HAL_RCC_PWR_CLK_ENABLE();
    __HAL_PWR_VOLTAGESCALING_CONFIG(PWR_REGULATOR_VOLTAGE_SCALE2);
    osc.OscillatorType = RCC_OSCILLATORTYPE_HSI;
    osc.HSIState = RCC_HSI_ON;
    osc.HSICalibrationValue = RCC_HSICALIBRATION_DEFAULT;
    osc.PLL.PLLState = RCC_PLL_NONE;
    if (HAL_RCC_OscConfig(&osc) != HAL_OK) {
        Error_Handler();
    }
    clk.ClockType = RCC_CLOCKTYPE_HCLK | RCC_CLOCKTYPE_SYSCLK | RCC_CLOCKTYPE_PCLK1 |
                    RCC_CLOCKTYPE_PCLK2;
    clk.SYSCLKSource = RCC_SYSCLKSOURCE_HSI;
    clk.AHBCLKDivider = RCC_SYSCLK_DIV1;
    clk.APB1CLKDivider = RCC_HCLK_DIV1;
    clk.APB2CLKDivider = RCC_HCLK_DIV1;
    if (HAL_RCC_ClockConfig(&clk, FLASH_LATENCY_0) != HAL_OK) {
        /* QEMU's STM32F405 does not model the RCC (HSIRDY reads 0), so
         * this fails there; the clock is then the reset one, HSI at
         * 16 MHz, which is what was asked for. */
    }
}

static void MX_TIM2_Init(void)
{
    htim2.Instance = TIM2;
    htim2.Init.Prescaler = 15; /* 1 MHz */
    htim2.Init.CounterMode = TIM_COUNTERMODE_UP;
    htim2.Init.Period = 499; /* an update every 0.5 ms */
    htim2.Init.ClockDivision = TIM_CLOCKDIVISION_DIV1;
    htim2.Init.AutoReloadPreload = TIM_AUTORELOAD_PRELOAD_DISABLE;
    if (HAL_TIM_Base_Init(&htim2) != HAL_OK) {
        Error_Handler();
    }
}

static void MX_USART2_UART_Init(void)
{
    huart2.Instance = USART2;
    huart2.Init.BaudRate = 115200;
    huart2.Init.WordLength = UART_WORDLENGTH_8B;
    huart2.Init.StopBits = UART_STOPBITS_1;
    huart2.Init.Parity = UART_PARITY_NONE;
    huart2.Init.Mode = UART_MODE_TX_RX;
    huart2.Init.HwFlowCtl = UART_HWCONTROL_NONE;
    huart2.Init.OverSampling = UART_OVERSAMPLING_16;
    if (HAL_UART_Init(&huart2) != HAL_OK) {
        Error_Handler();
    }
}

static void MX_GPIO_Init(void)
{
    GPIO_InitTypeDef gpio = {0};
    __HAL_RCC_GPIOA_CLK_ENABLE();
    HAL_GPIO_WritePin(LD2_GPIO_Port, LD2_Pin, GPIO_PIN_RESET);
    gpio.Pin = LD2_Pin;
    gpio.Mode = GPIO_MODE_OUTPUT_PP;
    gpio.Pull = GPIO_NOPULL;
    gpio.Speed = GPIO_SPEED_FREQ_LOW;
    HAL_GPIO_Init(LD2_GPIO_Port, &gpio);
}

void Error_Handler(void)
{
    __disable_irq();
    while (1) {
    }
}
