# Build the Backstep CubeIDE example the way STM32CubeIDE does (its
# Debug and Release configurations' compiler and linker options), with
# ST's HAL from scripts/fetch-stm32cube.sh. In STM32CubeIDE itself,
# follow docs/CUBEIDE.md instead.
#
#   make CUBE=<dir from fetch-stm32cube.sh>        both configurations
#
# Output: build/Debug/example.elf, build/Release/example.elf (and .bin).
#
# SPDX-License-Identifier: MIT

CUBE ?= $(HOME)/.cache/backstep/stm32cube
ROOT := ../..
HAL := $(CUBE)/stm32f4xx_hal_driver
DEV := $(CUBE)/cmsis_device_f4
CORE := $(CUBE)/cmsis_core

CC := arm-none-eabi-gcc
OBJCOPY := arm-none-eabi-objcopy
SIZE := arm-none-eabi-size

ARCH := -mcpu=cortex-m4 -mthumb -mfpu=fpv4-sp-d16 -mfloat-abi=hard
INCLUDES := $(addprefix -I,$(abspath Core/Inc $(HAL)/Inc $(DEV)/Include $(CORE)/Include $(ROOT)/recorder/include))
DEFINES := -DUSE_HAL_DRIVER -DSTM32F411xE
COMMON := $(ARCH) -std=gnu11 $(DEFINES) $(INCLUDES) -ffunction-sections -fdata-sections -Wall \
          -fstack-usage --specs=nano.specs
DEBUG_FLAGS := $(COMMON) -g3 -DDEBUG -O0
RELEASE_FLAGS := $(COMMON) -Os
LDFLAGS := $(ARCH) -T STM32F411RETX_FLASH.ld --specs=nosys.specs -Wl,--gc-sections -static \
           --specs=nano.specs -Wl,--start-group -lc -lm -Wl,--end-group

HAL_SRC := $(addprefix $(HAL)/Src/stm32f4xx_hal, .c _cortex.c _rcc.c _rcc_ex.c _gpio.c _dma.c \
           _dma_ex.c _exti.c _flash.c _flash_ex.c _pwr.c _pwr_ex.c _tim.c _tim_ex.c _uart.c)
# Backstep: the recorder's sources (in CubeIDE, a source folder).
BACKSTEP_SRC := $(addprefix $(ROOT)/recorder/src/, backstep.c record.c record_dma.c snapshot.c \
                irq_record.c thumb_ldst.c mpu_trap.c cube.c)
SRC := $(wildcard Core/Src/*.c) $(DEV)/Source/Templates/system_stm32f4xx.c $(HAL_SRC) $(BACKSTEP_SRC)
STARTUP := $(DEV)/Source/Templates/gcc/startup_stm32f411xe.s

.PHONY: all clean
all: build/Debug/example.bin build/Release/example.bin

build/Debug/example.elf: $(SRC) $(STARTUP) STM32F411RETX_FLASH.ld $(wildcard Core/Inc/*.h) $(wildcard $(ROOT)/recorder/include/*.h)
	@mkdir -p $(@D)
	cd $(@D) && $(CC) $(DEBUG_FLAGS) -c $(abspath $(SRC)) -x assembler-with-cpp $(abspath $(STARTUP))
	$(CC) -o $@ $(@D)/*.o $(LDFLAGS) -Wl,-Map=$(@:.elf=.map)
	$(SIZE) $@

build/Release/example.elf: $(SRC) $(STARTUP) STM32F411RETX_FLASH.ld $(wildcard Core/Inc/*.h) $(wildcard $(ROOT)/recorder/include/*.h)
	@mkdir -p $(@D)
	cd $(@D) && $(CC) $(RELEASE_FLAGS) -c $(abspath $(SRC)) -x assembler-with-cpp $(abspath $(STARTUP))
	$(CC) -o $@ $(@D)/*.o $(LDFLAGS) -Wl,-Map=$(@:.elf=.map)
	$(SIZE) $@

%.bin: %.elf
	$(OBJCOPY) -O binary $< $@

clean:
	rm -rf build
