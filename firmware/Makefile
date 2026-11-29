# Backstep example and test firmware.
#
#   make            build every target into build/ (GCC only)
#   make qemu-test  build and run the QEMU tests (exit code = result)
#   make cc-test    M1 capture comparison; also needs clang and LLVM dev
#                   files to build the pass plugin (tools/clang-mmio-pass)
#   make clean
#
# Requires the Arm GNU toolchain (arm-none-eabi-gcc). QEMU tests also need
# qemu-system-arm.
#
# SPDX-License-Identifier: MIT

CROSS   ?= arm-none-eabi-
CC      := $(CROSS)gcc
OBJCOPY := $(CROSS)objcopy
SIZE    := $(CROSS)size
QEMU    ?= qemu-system-arm

BUILD   := build
ROOT    := ..

# The test images build soft-float (ADR 0002), except those that test
# floating-point recording (M7), which build as STM32CubeIDE does.
ARCHFLAGS := -mcpu=cortex-m4 -mthumb -mfloat-abi=soft
FPUFLAGS := -mcpu=cortex-m4 -mthumb -mfloat-abi=hard -mfpu=fpv4-sp-d16 -fno-math-errno
CFLAGS  := $(ARCHFLAGS) -std=c99 -O2 -g3 -Wall -Wextra -Werror -Wshadow \
           -Wstrict-prototypes -Wmissing-prototypes -ffreestanding \
           -ffunction-sections -fdata-sections \
           -I common -I $(ROOT)/recorder/include
LDFLAGS := $(ARCHFLAGS) -nostdlib -nostartfiles -Wl,--gc-sections \
           -Wl,--fatal-warnings -Wl,--no-warn-rwx-segments -Wl,-z,noexecstack

COMMON_SRC := common/startup_cm4.c common/libc_min.c $(ROOT)/recorder/src/backstep.c

QEMU_DIR   := targets/qemu-mps2-an386
QEMU_ELF   := $(BUILD)/qemu-mps2-an386/hello.elf
QEMU_TRAP  := $(BUILD)/qemu-mps2-an386/mmio_trap_test.elf
QEMU_IRQ   := $(BUILD)/qemu-mps2-an386/irq_position_test.elf
QEMU_IRQ0  := $(BUILD)/qemu-mps2-an386/irq_position_test_O0.elf
QEMU_SNAP  := $(BUILD)/qemu-mps2-an386/snapshot_test.elf
QEMU_REPLAY := $(BUILD)/qemu-mps2-an386/replay_test.elf
QEMU_REPLAY_IRQ := $(BUILD)/qemu-mps2-an386/replay_irq_test.elf
QEMU_REPLAY_IRQ_FP := $(BUILD)/qemu-mps2-an386/replay_irq_test_fp.elf
QEMU_FLIGHT := $(BUILD)/qemu-mps2-an386/replay_irq_test_flight.elf
QEMU_FLIGHT_FP := $(BUILD)/qemu-mps2-an386/replay_irq_test_flight_fp.elf
QEMU_FP_PROBE := $(BUILD)/qemu-mps2-an386/fp_probe_test.elf
QEMU_REPLAY_DMA := $(BUILD)/qemu-mps2-an386/replay_dma_test.elf
QEMU_DEMO := $(BUILD)/qemu-mps2-an386/demo_overrun.elf
QEMU_DEMO_STACK := $(BUILD)/qemu-mps2-an386/demo_stack.elf
QEMU_DEMO_RACE := $(BUILD)/qemu-mps2-an386/demo_race.elf
NUCLEO_ELF := $(BUILD)/nucleo-f411re/blinky.elf
NUCLEO_TRAP := $(BUILD)/nucleo-f411re/mmio_trap_hw.elf
NUCLEO_EXCL := $(BUILD)/nucleo-f411re/exclusive_hw.elf
NUCLEO_REC := $(BUILD)/nucleo-f411re/record_hw.elf
NUCLEO_REC_IRQ := $(BUILD)/nucleo-f411re/record_irq_hw.elf
NUCLEO_REC_IRQ_FP := $(BUILD)/nucleo-f411re/record_irq_hw_fp.elf
NUCLEO_FLIGHT := $(BUILD)/nucleo-f411re/record_irq_hw_flight.elf
NUCLEO_REC_DMA := $(BUILD)/nucleo-f411re/record_dma_hw.elf

TRAP_SRC := $(ROOT)/recorder/src/thumb_ldst.c $(ROOT)/recorder/src/mpu_trap.c
CMP_MPU  := $(BUILD)/qemu-mps2-an386/capture_compare_mpu.elf
CMP_CC   := $(BUILD)/qemu-mps2-an386/capture_compare_cc.elf
WORK_CC  := $(BUILD)/qemu-mps2-an386/capture_workload_cc.o

CLANG       ?= clang
PASS_DIR    := $(ROOT)/tools/clang-mmio-pass
PASS_PLUGIN := $(PASS_DIR)/build/libBackstepMmioPass.so
CLANG_FLAGS := --target=arm-none-eabi -mthumb -mcpu=cortex-m4 -mfloat-abi=soft \
               -std=c99 -O2 -g -Wall -Wextra -Werror -ffreestanding -fno-builtin \
               -fshort-enums \
               -ffunction-sections -fdata-sections

.PHONY: quickstart all clean qemu-test cc-test irq-test snapshot-test replay-test replay-irq-test replay-irq-fp-test fp-probe-test replay-dma-test gdb-test why-test
all: $(QEMU_ELF) $(QEMU_TRAP) $(CMP_MPU) $(QEMU_IRQ) $(QEMU_IRQ0) $(QEMU_SNAP) $(QEMU_REPLAY) $(QEMU_REPLAY_IRQ) $(QEMU_REPLAY_IRQ_FP) $(QEMU_FLIGHT) $(QEMU_FLIGHT_FP) $(QEMU_FP_PROBE) $(QEMU_REPLAY_DMA) $(QEMU_DEMO) $(QEMU_DEMO_STACK) $(QEMU_DEMO_RACE) $(NUCLEO_ELF) $(NUCLEO_ELF:.elf=.bin) $(NUCLEO_ELF:.elf=.hex) \
     $(NUCLEO_TRAP) $(NUCLEO_TRAP:.elf=.bin) $(NUCLEO_EXCL) $(NUCLEO_EXCL:.elf=.bin) \
     $(NUCLEO_REC) $(NUCLEO_REC:.elf=.bin) $(NUCLEO_REC_IRQ) $(NUCLEO_REC_IRQ:.elf=.bin) \
     $(NUCLEO_REC_IRQ_FP) $(NUCLEO_REC_IRQ_FP:.elf=.bin) $(NUCLEO_REC_DMA) $(NUCLEO_REC_DMA:.elf=.bin) \
     $(NUCLEO_FLIGHT) $(NUCLEO_FLIGHT:.elf=.bin)

$(BUILD)/qemu-mps2-an386/hello.elf: targets/qemu-mps2-an386/hello.c $(COMMON_SRC) targets/qemu-mps2-an386/link.ld common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) $(LDFLAGS) -T targets/qemu-mps2-an386/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/qemu-mps2-an386/hello.c $(COMMON_SRC) -lgcc
	$(SIZE) $@

$(QEMU_TRAP): $(QEMU_DIR)/mmio_trap_test.c common/mmio_forms.S $(COMMON_SRC) $(TRAP_SRC) $(QEMU_DIR)/link.ld common/qemu_test.h $(ROOT)/recorder/include/backstep_mmio.h $(ROOT)/recorder/src/thumb_ldst.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/mmio_trap_test.c common/mmio_forms.S \
	    $(COMMON_SRC) $(TRAP_SRC) -lgcc
	$(SIZE) $@

$(CMP_MPU): $(QEMU_DIR)/capture_compare.c $(QEMU_DIR)/capture_workload.c $(QEMU_DIR)/capture_workload.h $(COMMON_SRC) $(TRAP_SRC) common/qemu_test.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/capture_compare.c $(QEMU_DIR)/capture_workload.c \
	    $(COMMON_SRC) $(TRAP_SRC) -lgcc

$(QEMU_IRQ): $(QEMU_DIR)/irq_position_test.c $(COMMON_SRC) $(ROOT)/recorder/src/irq_record.c $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/irq_position_test.c \
	    $(COMMON_SRC) $(ROOT)/recorder/src/irq_record.c -lgcc
	$(SIZE) $@

# Same test built without optimisation: debug builds keep everything on the
# stack, a different stress for interrupt-position keys.
$(QEMU_IRQ0): $(QEMU_DIR)/irq_position_test.c $(COMMON_SRC) $(ROOT)/recorder/src/irq_record.c $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(subst -O2,-O0,$(CFLAGS)) $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/irq_position_test.c \
	    $(COMMON_SRC) $(ROOT)/recorder/src/irq_record.c -lgcc

$(QEMU_SNAP): $(QEMU_DIR)/snapshot_test.c $(COMMON_SRC) $(ROOT)/recorder/src/snapshot.c $(ROOT)/recorder/src/snapshot_resume.c $(ROOT)/recorder/include/backstep_snapshot.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/snapshot_test.c \
	    $(COMMON_SRC) $(ROOT)/recorder/src/snapshot.c $(ROOT)/recorder/src/snapshot_resume.c -lgcc

RECORD_SRC := $(ROOT)/recorder/src/record.c $(ROOT)/recorder/src/record_dma.c $(ROOT)/recorder/src/snapshot.c $(ROOT)/recorder/src/irq_record.c $(TRAP_SRC) \
              $(ROOT)/recorder/src/flight.c $(ROOT)/recorder/src/bs_pack.c
$(QEMU_REPLAY): $(QEMU_DIR)/replay_test.c $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_snapshot.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/replay_test.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(QEMU_REPLAY_IRQ): $(QEMU_DIR)/replay_irq_test.c $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/replay_irq_test.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(QEMU_REPLAY_IRQ_FP): $(QEMU_DIR)/replay_irq_test.c $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) -DBS_TEST_FPU -I $(ROOT)/recorder/src \
	    $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/replay_irq_test.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

FLIGHT_DEPS := $(QEMU_DIR)/replay_irq_test.c $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_flight.h $(ROOT)/recorder/include/backstep_irq.h $(ROOT)/recorder/src/bs_pack.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
$(QEMU_FLIGHT): $(FLIGHT_DEPS)
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -DBS_TEST_FLIGHT -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/replay_irq_test.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(QEMU_FLIGHT_FP): $(FLIGHT_DEPS)
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) -DBS_TEST_FPU -DBS_TEST_FLIGHT -I $(ROOT)/recorder/src \
	    $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/replay_irq_test.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(QEMU_REPLAY_DMA): $(QEMU_DIR)/replay_dma_test.c $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(ROOT)/recorder/include/backstep_mmio.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/replay_dma_test.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(QEMU_FP_PROBE): $(QEMU_DIR)/fp_probe_test.c common/fp_probe.c common/fp_probe.h common/startup_cm4.c common/libc_min.c $(QEMU_DIR)/link.ld common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) \
	    $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/fp_probe_test.c common/fp_probe.c common/startup_cm4.c common/libc_min.c -lgcc
	$(SIZE) $@

$(BUILD)/qemu-mps2-an386/demo_%.elf: $(QEMU_DIR)/demo_%.c $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $< $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

# The quick start's firmware (examples/quickstart): the overrun demo,
# with the build directory left out of its debug information so that the
# committed ELF names its sources relative to the repository
# (firmware/targets/...). scripts/make-quickstart.sh records it.
QUICKSTART := $(BUILD)/quickstart/demo_overrun.elf
$(QUICKSTART): $(QEMU_DIR)/demo_overrun.c $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -fdebug-prefix-map=$(abspath .)=firmware -I $(ROOT)/recorder/src $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -o $@ $< $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

quickstart: $(QUICKSTART)

# Needs the host tools: cargo build --release (in host/).
replay-test: $(QEMU_REPLAY)
	python3 $(ROOT)/scripts/replay-test.py --backstep $(ROOT)/host/target/release/backstep \
	    --elf $(QEMU_REPLAY)

gdb-test: $(QEMU_REPLAY) $(QEMU_REPLAY_IRQ) $(QEMU_DEMO)
	python3 $(ROOT)/scripts/gdb-test.py --backstep $(ROOT)/host/target/release/backstep \
	    --firmware $(BUILD)/qemu-mps2-an386

why-test: $(QEMU_REPLAY_IRQ) $(QEMU_DEMO) $(QEMU_DEMO_STACK) $(QEMU_DEMO_RACE)
	python3 $(ROOT)/scripts/why-test.py --backstep $(ROOT)/host/target/release/backstep \
	    --firmware $(BUILD)/qemu-mps2-an386

replay-irq-test: $(QEMU_REPLAY_IRQ)
	python3 $(ROOT)/scripts/replay-irq-test.py --backstep $(ROOT)/host/target/release/backstep \
	    --elf $(QEMU_REPLAY_IRQ)

# The same with the FPU (M7): fewer runs, the trace compares S0-S31 too.
replay-irq-fp-test: $(QEMU_REPLAY_IRQ_FP)
	python3 $(ROOT)/scripts/replay-irq-test.py --backstep $(ROOT)/host/target/release/backstep \
	    --elf $(QEMU_REPLAY_IRQ_FP) --fpu --runs 40 --crashes 5 --ambiguous 10 --traces 3

# The floating-point probe on QEMU and the emulator, against the expected
# results the NUCLEO-F411RE image is compared with on the board (M7).
fp-probe-test: $(QEMU_FP_PROBE)
	python3 $(ROOT)/scripts/fp-probe-test.py --emu-trace $(ROOT)/host/target/release/backstep-emu-trace \
	    --elf $(QEMU_FP_PROBE)

# DMA buffers (M7): a script writes the buffer through QEMU's GDB stub
# while the program runs; every recording must replay exactly.
replay-dma-test: $(QEMU_REPLAY_DMA)
	python3 $(ROOT)/scripts/replay-dma-test.py --backstep $(ROOT)/host/target/release/backstep \
	    --elf $(QEMU_REPLAY_DMA)

snapshot-test: $(QEMU_SNAP)
	$(ROOT)/scripts/snapshot-restore-test.sh $(QEMU_SNAP)

irq-test: $(QEMU_IRQ) $(QEMU_IRQ0)
	$(ROOT)/scripts/irq-position-test.sh $(QEMU_IRQ) $(QEMU_IRQ0)

$(PASS_PLUGIN): $(PASS_DIR)/BackstepMmioPass.cpp $(PASS_DIR)/Makefile
	$(MAKE) -C $(PASS_DIR)

$(WORK_CC): $(QEMU_DIR)/capture_workload.c $(QEMU_DIR)/capture_workload.h $(PASS_PLUGIN)
	@mkdir -p $(@D)
	$(CLANG) $(CLANG_FLAGS) -fpass-plugin=$(PASS_PLUGIN) -c -o $@ $<

$(CMP_CC): $(QEMU_DIR)/capture_compare.c $(WORK_CC) $(COMMON_SRC) $(ROOT)/recorder/src/cc_hooks.c common/qemu_test.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -DUSE_CC $(LDFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/capture_compare.c $(WORK_CC) \
	    $(COMMON_SRC) $(ROOT)/recorder/src/cc_hooks.c -lgcc

cc-test: $(CMP_MPU) $(CMP_CC)
	$(ROOT)/scripts/capture-compare.sh $(CMP_MPU) $(CMP_CC) $(WORK_CC)

$(BUILD)/nucleo-f411re/blinky.elf: targets/nucleo-f411re/blinky.c $(COMMON_SRC) targets/nucleo-f411re/link.ld
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) $(LDFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/blinky.c $(COMMON_SRC) -lgcc
	$(SIZE) $@

$(NUCLEO_TRAP): targets/nucleo-f411re/mmio_trap_hw.c targets/nucleo-f411re/nucleo_test.h common/mmio_forms.S $(COMMON_SRC) $(TRAP_SRC) targets/nucleo-f411re/link.ld common/test_harness.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I targets/nucleo-f411re -I $(ROOT)/recorder/src $(LDFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/mmio_trap_hw.c common/mmio_forms.S \
	    $(COMMON_SRC) $(TRAP_SRC) -lgcc
	$(SIZE) $@

$(NUCLEO_EXCL): targets/nucleo-f411re/exclusive_hw.c targets/nucleo-f411re/nucleo_test.h $(COMMON_SRC) targets/nucleo-f411re/link.ld common/test_harness.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I targets/nucleo-f411re $(LDFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/exclusive_hw.c $(COMMON_SRC) -lgcc
	$(SIZE) $@

$(NUCLEO_REC): targets/nucleo-f411re/record_hw.c targets/nucleo-f411re/nucleo_test.h $(COMMON_SRC) $(RECORD_SRC) targets/nucleo-f411re/link.ld common/test_harness.h $(ROOT)/recorder/include/backstep_record.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I targets/nucleo-f411re -I $(ROOT)/recorder/src $(LDFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/record_hw.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(NUCLEO_REC_IRQ): targets/nucleo-f411re/record_irq_hw.c targets/nucleo-f411re/nucleo_test.h $(COMMON_SRC) $(RECORD_SRC) targets/nucleo-f411re/link.ld common/test_harness.h $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I targets/nucleo-f411re -I $(ROOT)/recorder/src $(LDFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/record_irq_hw.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(NUCLEO_FLIGHT): targets/nucleo-f411re/record_irq_hw.c targets/nucleo-f411re/record_irq_hw_flight.h targets/nucleo-f411re/nucleo_test.h $(COMMON_SRC) $(RECORD_SRC) targets/nucleo-f411re/link.ld common/test_harness.h $(ROOT)/recorder/include/backstep_flight.h $(ROOT)/recorder/include/backstep_irq.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -DBS_TEST_FLIGHT -I targets/nucleo-f411re -I $(ROOT)/recorder/src $(LDFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/record_irq_hw.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(NUCLEO_REC_DMA): targets/nucleo-f411re/record_dma_hw.c targets/nucleo-f411re/nucleo_test.h $(COMMON_SRC) $(RECORD_SRC) targets/nucleo-f411re/link.ld common/test_harness.h $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(ROOT)/recorder/include/backstep_mmio.h
	@mkdir -p $(@D)
	$(CC) $(CFLAGS) -I targets/nucleo-f411re -I $(ROOT)/recorder/src $(LDFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/record_dma_hw.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

$(NUCLEO_REC_IRQ_FP): targets/nucleo-f411re/record_irq_hw.c common/fp_probe.c common/fp_probe.h targets/nucleo-f411re/nucleo_test.h $(COMMON_SRC) $(RECORD_SRC) targets/nucleo-f411re/link.ld common/test_harness.h $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) -DBS_TEST_FPU -I targets/nucleo-f411re -I $(ROOT)/recorder/src \
	    $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/record_irq_hw.c common/fp_probe.c $(COMMON_SRC) $(RECORD_SRC) -lgcc
	$(SIZE) $@

%.bin: %.elf
	$(OBJCOPY) -O binary $< $@

%.hex: %.elf
	$(OBJCOPY) -O ihex $< $@

qemu-test: $(QEMU_ELF) $(QEMU_TRAP)
	$(ROOT)/scripts/qemu-run.sh $(QEMU_ELF)
	QEMU_EXTRA_ARGS="-icount shift=0" $(ROOT)/scripts/qemu-run.sh $(QEMU_TRAP)
	QEMU_EXTRA_ARGS="-icount shift=0" SEMIHOST_ARG=real-fault $(ROOT)/scripts/qemu-run.sh $(QEMU_TRAP)

clean:
	rm -rf $(BUILD)

# ---- FreeRTOS (M8): needs the kernel, from scripts/fetch-freertos.sh ----
FREERTOS ?= $(HOME)/.cache/backstep/freertos-kernel
RTOS_DIR := $(BUILD)/qemu-mps2-an386/rtos
RTOS_KERNEL := tasks.c queue.c list.c portable/GCC/ARM_CM4F/port.c portable/MemMang/heap_4.c
RTOS_INC := -I common/freertos -I $(FREERTOS)/include -I $(FREERTOS)/portable/GCC/ARM_CM4F
QEMU_RTOS := $(BUILD)/qemu-mps2-an386/rtos_demo.elf

# The kernel is FreeRTOS's own code: built with its usual warnings (not
# ours, which are errors) and the same code generation.
$(RTOS_DIR)/kernel.a: $(addprefix $(FREERTOS)/,$(RTOS_KERNEL)) common/freertos/FreeRTOSConfig.h
	@mkdir -p $(RTOS_DIR)/obj
	cd $(RTOS_DIR)/obj && $(CC) $(FPUFLAGS) -std=c99 -O2 -g3 -Wall -ffreestanding -ffunction-sections -fdata-sections \
	    $(addprefix -I $(CURDIR)/,common/freertos) -I $(FREERTOS)/include -I $(FREERTOS)/portable/GCC/ARM_CM4F \
	    -c $(addprefix $(FREERTOS)/,$(RTOS_KERNEL))
	$(CROSS)ar rcs $@ $(RTOS_DIR)/obj/*.o

$(QEMU_RTOS): $(QEMU_DIR)/rtos_demo.c $(RTOS_DIR)/kernel.a $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) $(RTOS_INC) -I $(ROOT)/recorder/src \
	    $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/rtos_demo.c $(COMMON_SRC) $(RECORD_SRC) $(RTOS_DIR)/kernel.a -lgcc
	$(SIZE) $@

QEMU_RTOS_FLIGHT := $(BUILD)/qemu-mps2-an386/rtos_demo_flight.elf
$(QEMU_RTOS_FLIGHT): $(QEMU_DIR)/rtos_demo.c $(RTOS_DIR)/kernel.a $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_flight.h $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) $(RTOS_INC) -DBS_TEST_FLIGHT -I $(ROOT)/recorder/src \
	    $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/rtos_demo.c $(COMMON_SRC) $(RECORD_SRC) $(RTOS_DIR)/kernel.a -lgcc
	$(SIZE) $@

QEMU_RTOS_RACE := $(BUILD)/qemu-mps2-an386/rtos_race.elf

$(QEMU_RTOS_RACE): $(QEMU_DIR)/rtos_race.c $(RTOS_DIR)/kernel.a $(COMMON_SRC) $(RECORD_SRC) $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h $(QEMU_DIR)/link.ld common/qemu_test.h common/semihost.h
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) $(RTOS_INC) -I $(ROOT)/recorder/src \
	    $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T $(QEMU_DIR)/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ $(QEMU_DIR)/rtos_race.c $(COMMON_SRC) $(RECORD_SRC) $(RTOS_DIR)/kernel.a -lgcc
	$(SIZE) $@

# The NUCLEO-F411RE image: the kernel again, for its 16 MHz clock and a
# smaller heap.
NUCLEO_RTOS_DIR := $(BUILD)/nucleo-f411re/rtos
NUCLEO_RTOS_DEFS := -DBS_RTOS_CPU_HZ=16000000u -DconfigTOTAL_HEAP_SIZE=20480
NUCLEO_REC_RTOS := $(BUILD)/nucleo-f411re/record_rtos_hw.elf

$(NUCLEO_RTOS_DIR)/kernel.a: $(addprefix $(FREERTOS)/,$(RTOS_KERNEL)) common/freertos/FreeRTOSConfig.h
	@mkdir -p $(NUCLEO_RTOS_DIR)/obj
	cd $(NUCLEO_RTOS_DIR)/obj && $(CC) $(FPUFLAGS) $(NUCLEO_RTOS_DEFS) -std=c99 -O2 -g3 -Wall -ffreestanding \
	    -ffunction-sections -fdata-sections $(addprefix -I $(CURDIR)/,common/freertos) -I $(FREERTOS)/include \
	    -I $(FREERTOS)/portable/GCC/ARM_CM4F -c $(addprefix $(FREERTOS)/,$(RTOS_KERNEL))
	$(CROSS)ar rcs $@ $(NUCLEO_RTOS_DIR)/obj/*.o

$(NUCLEO_REC_RTOS): targets/nucleo-f411re/record_rtos_hw.c $(NUCLEO_RTOS_DIR)/kernel.a targets/nucleo-f411re/nucleo_test.h $(COMMON_SRC) $(RECORD_SRC) targets/nucleo-f411re/link.ld common/test_harness.h $(ROOT)/recorder/include/backstep_record.h $(ROOT)/recorder/include/backstep_irq.h
	@mkdir -p $(@D)
	$(CC) $(filter-out $(ARCHFLAGS),$(CFLAGS)) $(FPUFLAGS) $(NUCLEO_RTOS_DEFS) $(RTOS_INC) -I targets/nucleo-f411re \
	    -I $(ROOT)/recorder/src $(filter-out $(ARCHFLAGS),$(LDFLAGS)) $(FPUFLAGS) -T targets/nucleo-f411re/link.ld \
	    -Wl,-Map=$(@:.elf=.map) -o $@ targets/nucleo-f411re/record_rtos_hw.c $(COMMON_SRC) $(RECORD_SRC) \
	    $(NUCLEO_RTOS_DIR)/kernel.a -lgcc
	$(SIZE) $@

.PHONY: rtos rtos-test
rtos: $(QEMU_RTOS) $(QEMU_RTOS_RACE) $(QEMU_RTOS_FLIGHT) $(NUCLEO_REC_RTOS) $(NUCLEO_REC_RTOS:.elf=.bin)

rtos-test: $(QEMU_RTOS)
	python3 $(ROOT)/scripts/replay-rtos-test.py --backstep $(ROOT)/host/target/release/backstep \
	    --elf $(QEMU_RTOS)
