# Backstep in an STM32CubeIDE project (NUCLEO-F411RE)

A project laid out as STM32CubeMX generates one, using the STM32 HAL:
clocks, GPIO (LD2), USART2 with interrupt-driven reception, TIM2
interrupts with a floating-point callback, and `HAL_Delay`. Backstep is
added with the six lines that [docs/CUBEIDE.md](../../docs/CUBEIDE.md)
lists; search for "Backstep" in `Core/Src/main.c`,
`Core/Inc/stm32f4xx_hal_conf.h` and `STM32F411RETX_FLASH.ld`.

The program records 5 short runs and sends each over the ST-LINK's
virtual COM port.

```console
$ scripts/fetch-stm32cube.sh                      # ST's HAL, CMSIS (pinned)
$ make -C examples/stm32cubeide-nucleo-f411re     # Debug and Release, as CubeIDE builds
$ # flash build/Debug/example.bin, capture the COM port to capture.txt, then:
$ backstep import capture.txt                     # run-1.bsr ... run-5.bsr
$ backstep replay examples/stm32cubeide-nucleo-f411re/build/Debug/example.elf run-1.bsr
```

`scripts/hil/m7_cube_nucleo_f411re.py <port>` does the capture, import
and replay in one step. CI runs both builds on QEMU's STM32F405
(`scripts/qemu-nucleo-irq-smoke.py --cube`).

The ST sources (HAL driver, CMSIS) are not in this repository;
`scripts/fetch-stm32cube.sh` fetches them at pinned releases.
