#!/usr/bin/env bash
# Run every automated check, exactly as CI does. A pull request is only
# merged when this script passes locally *and* in GitHub Actions.
#
# Usage: scripts/ci.sh            (all checks)
#        scripts/ci.sh rust|recorder|firmware
#
# SPDX-License-Identifier: MIT
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
what="${1:-all}"

step() { printf '\n==> %s\n' "$*"; }

run_rust() {
    step "Rust: formatting"
    (cd host && cargo fmt --all -- --check)
    step "Rust: clippy (warnings are errors)"
    (cd host && cargo clippy --locked --all-targets -- -D warnings)
    step "Rust: tests"
    (cd host && cargo test --locked)
    step "Rust: docs build without warnings"
    (cd host && RUSTDOCFLAGS="-D warnings" cargo doc --locked --no-deps)
    step "Docs site: builds; every link and heading anchor in the documentation resolves"
    python3 scripts/docs-site.py
    # The seed comes from the commit, so each commit tries other inputs and
    # a failure is reproduced by running the same seed again.
    local seed
    seed=$((16#$(git rev-parse --short=8 HEAD 2>/dev/null || echo 1)))
    step "Fuzz: recordings, replay, serial text, mkdbg bundles, MCP requests; 60 s each with overflow checks (seed $seed)"
    (cd host && cargo run --locked --profile fuzz -p backstep-fuzz -- all --seconds 60 --seed "$seed" --out target/fuzz-failures)
}

run_recorder() {
    step "Recorder: host unit tests (ASan + UBSan)"
    make -C recorder clean test
}

run_firmware() {
    step "Firmware: build all targets (warnings are errors)"
    make -C firmware clean all
    step "Recorder: capture code fits in the dead stack it zeroes (-O0, -O2, -Os)"
    python3 scripts/check-stack-usage.py
    step "Firmware: QEMU mps2-an386 tests (self-test, MPU trap, genuine-fault mode)"
    make -C firmware qemu-test
    step "Firmware: MPU trap vs Clang pass capture comparison"
    make -C firmware cc-test
    step "Firmware: 14,000 recorded interrupt positions vs QEMU instruction trace"
    make -C firmware irq-test
    step "Firmware: snapshot restored into a fresh machine continues identically"
    make -C firmware snapshot-test
    step "Firmware: NUCLEO-F411RE smoke test on QEMU netduinoplus2"
    scripts/qemu-nucleo-smoke.sh firmware/build/nucleo-f411re/blinky.elf
    step "Firmware: NUCLEO-F411RE MPU trap test runs end to end on QEMU netduinoplus2"
    scripts/qemu-nucleo-trap-smoke.sh firmware/build/nucleo-f411re/mmio_trap_hw.elf
    step "Firmware: NUCLEO-F411RE exclusive-monitor test runs end to end on QEMU netduinoplus2"
    scripts/qemu-nucleo-excl-smoke.sh firmware/build/nucleo-f411re/exclusive_hw.elf
    step "Firmware: host CLI agrees with recorder CRC on built image"
    local bin=firmware/build/nucleo-f411re/blinky.bin
    local ours theirs
    ours="$(cd host && cargo run --quiet --locked -p backstep-cli -- crc32 "../$bin" | cut -d' ' -f1)"
    theirs="$(python3 -c 'import sys,zlib; print("%08X" % zlib.crc32(open(sys.argv[1],"rb").read()))' "$bin")"
    if [[ "$ours" != "$theirs" ]]; then
        echo "CRC mismatch: backstep=$ours zlib=$theirs" >&2
        exit 1
    fi
    echo "PASS backstep crc32 == zlib crc32 ($ours)"
    step "Emulator: 1,000,000 instructions of random programs (Thumb, Thumb-2, exceptions) identical to QEMU, registers and memory"
    (cd host && cargo build --locked --release -p backstep-emu)
    python3 scripts/emu-difftest.py --emu host/target/release/backstep-emu-trace \
        --programs 460 --length 1500 --seed "${EMU_DIFFTEST_SEED:-1}" --jobs "$(nproc)" \
        --min-instructions 1000000
    step "Emulator: 1,000,000 floating-point instructions (FPv4-SP, mixed with integer code and exceptions) identical to QEMU, S0-S31 and FPSCR included"
    python3 scripts/emu-difftest.py --emu host/target/release/backstep-emu-trace --fpu \
        --programs 520 --length 4000 --seed "${EMU_DIFFTEST_SEED:-1}" --jobs "$(nproc)" \
        --min-fp-instructions 1000000
    step "Emulator: decoder, exception model and floating-point unit line coverage >= 90%"
    scripts/emu-coverage.sh --min 90
    step "Replay: 10 recorded polling programs replayed instruction for instruction vs QEMU; corrupted recordings detected"
    (cd host && cargo build --locked --release -p backstep-cli)
    make -C firmware replay-test
    step "Replay: nested interrupts from 3 sources at random rates, 100 of 100 QEMU runs replay exactly; crashes; traces vs QEMU; corrupted IRQS detected"
    make -C firmware replay-irq-test
    step "Replay with the FPU: hard-float firmware with FP work in the main code and handlers, 40 of 40 QEMU runs replay exactly; crashes; traces vs QEMU with S0-S31"
    make -C firmware replay-irq-fp-test
    step "Recorder: no floating-point instructions in the capture code of a hard-float image"
    python3 scripts/check-recorder-no-fpu.py firmware/build/qemu-mps2-an386/replay_irq_test_fp.elf
    python3 scripts/check-recorder-no-fpu.py firmware/build/nucleo-f411re/record_irq_hw_fp.elf
    step "Flight recorder: 40 runs keep the last stretch in rings and replay exactly; crashes; resets survived, watchdog resets recovered as open ends; damage refused; 4 traces equal QEMU's from a late checkpoint; RAM budget from the map; overhead targets"
    make -C firmware build/qemu-mps2-an386/replay_irq_test_flight.elf build/qemu-mps2-an386/replay_irq_test_flight_fp.elf \
        build/qemu-mps2-an386/mmio_trap_test.elf
    python3 scripts/replay-flight-test.py --backstep host/target/release/backstep \
        --elf firmware/build/qemu-mps2-an386/replay_irq_test_flight.elf \
        --fp-elf firmware/build/qemu-mps2-an386/replay_irq_test_flight_fp.elf \
        --trap-elf firmware/build/qemu-mps2-an386/mmio_trap_test.elf --traces 4
    python3 scripts/check-recorder-no-fpu.py firmware/build/qemu-mps2-an386/replay_irq_test_flight_fp.elf
    step "mkdbg: 9 QEMU crashes (soft-float, hard-float, flight recorder) exported as mkdbg crash reports in wire's layout; pc equals the fault handler's; check agrees with the replay and reports changed dumps"
    python3 scripts/mkdbg-test.py --backstep host/target/release/backstep \
        --elf firmware/build/qemu-mps2-an386/replay_irq_test.elf \
        --elf firmware/build/qemu-mps2-an386/replay_irq_test_fp.elf \
        --elf firmware/build/qemu-mps2-an386/replay_irq_test_flight_fp.elf
    step "FPU probe: 1,600 edge cases and 10 implementation-defined behaviours, QEMU and the emulator equal the expected file the board is checked against"
    make -C firmware fp-probe-test
    step "DMA: a buffer written behind the CPU's back (through QEMU's GDB stub), 10 of 10 runs replay exactly; changed DMA loads and a missing DMAR chunk detected"
    make -C firmware replay-dma-test
    step "GDB: 30 scripted sessions against backstep gdb (forwards and backwards, breakpoints, watchpoints, the demo bug)"
    make -C firmware gdb-test
    step "Queries: backstep why and timeline trace three example bugs (overrun, stack overflow, race) to their source lines"
    make -C firmware why-test
    step "Replay: NUCLEO-F411RE image records itself on QEMU netduinoplus2, sends the recording over USART2, replays identically"
    python3 scripts/qemu-nucleo-replay-smoke.py --backstep host/target/release/backstep \
        --elf firmware/build/nucleo-f411re/record_hw.elf
    step "Replay: NUCLEO-F411RE interrupt image records 20 runs and a crash on QEMU netduinoplus2, all replay exactly"
    python3 scripts/qemu-nucleo-irq-smoke.py --backstep host/target/release/backstep \
        --elf firmware/build/nucleo-f411re/record_irq_hw.elf
    step "Replay with the FPU: NUCLEO-F411RE hard-float image on QEMU netduinoplus2, its FPU probe equals the expected file, 20 runs and a crash replay exactly"
    python3 scripts/qemu-nucleo-irq-smoke.py --backstep host/target/release/backstep \
        --elf firmware/build/nucleo-f411re/record_irq_hw_fp.elf --fpu
    step "DMA: NUCLEO-F411RE DMA image on QEMU netduinoplus2 (no DMA model there), 10 recordings with trapped buffer loads replay exactly"
    python3 scripts/qemu-nucleo-irq-smoke.py --backstep host/target/release/backstep \
        --elf firmware/build/nucleo-f411re/record_dma_hw.elf --dma
    step "FreeRTOS: four tasks, queues and an interrupt, recorded from a task: 20 of 20 QEMU runs replay exactly; 2 traces equal QEMU's across context switches"
    rtos="$(scripts/fetch-freertos.sh)"
    make -C firmware rtos FREERTOS="$rtos"
    python3 scripts/replay-rtos-test.py --backstep host/target/release/backstep \
        --elf firmware/build/qemu-mps2-an386/rtos_demo.elf --runs 20 --traces 2
    step "FreeRTOS in GDB: info threads lists the tasks; a waiting task's registers, read from its stack, are the ones it resumes with"
    python3 scripts/gdb-rtos-test.py --backstep host/target/release/backstep \
        --elf firmware/build/qemu-mps2-an386/rtos_demo.elf
    step "FreeRTOS race: backstep why finds the lost update between two tasks and names them"
    python3 scripts/why-test.py --backstep host/target/release/backstep --firmware firmware/build/qemu-mps2-an386 \
        --rtos-race firmware/build/qemu-mps2-an386/rtos_race.elf
    step "Quick start: the README's commands, building backstep from scratch, reach the first replay and the answer within 5 minutes; the committed demo still matches its source"
    python3 scripts/quickstart-test.py --rerecord
    step "MCP: a scripted client, as a 2025-11-25 and a 2026-07-28 host, queries the timeline, asks who wrote a variable (the example bugs, the FreeRTOS race) and steps through a recording by instruction and by source line, every state and stop checked against the replay trace"
    python3 scripts/mcp-test.py --backstep host/target/release/backstep --firmware firmware/build/qemu-mps2-an386 \
        --rtos-elf firmware/build/qemu-mps2-an386/rtos_race.elf
    step "Flight recorder under FreeRTOS: checkpoints from a task, 5 of 5 recordings of the last stretch replay exactly"
    python3 scripts/replay-flight-test.py --backstep host/target/release/backstep \
        --elf firmware/build/qemu-mps2-an386/replay_irq_test_flight.elf \
        --rtos-elf firmware/build/qemu-mps2-an386/rtos_demo_flight.elf \
        --runs 0 --crashes 0 --resets 0 --watchdogs 0 --traces 0
    step "Flight recorder on the NUCLEO-F411RE image (QEMU netduinoplus2): a stopped recording survives a reset, one a reset cut short is recovered with an open end, both replay"
    python3 scripts/qemu-nucleo-irq-smoke.py --backstep host/target/release/backstep \
        --elf firmware/build/nucleo-f411re/record_irq_hw_flight.elf --flight
    step "FreeRTOS on the NUCLEO-F411RE image: 20 runs recorded from a task on QEMU netduinoplus2, all replay exactly"
    python3 scripts/qemu-nucleo-irq-smoke.py --backstep host/target/release/backstep \
        --elf firmware/build/nucleo-f411re/record_rtos_hw.elf --rtos
    step "STM32 HAL: the STM32CubeIDE example (ST's HAL, built as CubeIDE builds it, Debug and Release) records 5 runs on QEMU netduinoplus2, all replay exactly"
    cube="$(scripts/fetch-stm32cube.sh)"
    make -C examples/stm32cubeide-nucleo-f411re CUBE="$cube"
    python3 scripts/check-recorder-no-fpu.py examples/stm32cubeide-nucleo-f411re/build/Debug/example.elf
    for config in Debug Release; do
        python3 scripts/qemu-nucleo-irq-smoke.py --backstep host/target/release/backstep \
            --elf "examples/stm32cubeide-nucleo-f411re/build/$config/example.elf" --cube
    done
    step "Hardware test scripts: self-test against a simulated board"
    python3 scripts/hil/test_hil_scripts.py
}

case "$what" in
    all) run_rust; run_recorder; run_firmware ;;
    rust) run_rust ;;
    recorder) run_recorder ;;
    firmware) run_firmware ;;
    *) echo "unknown check group: $what" >&2; exit 2 ;;
esac

step "All checks passed ($what)"
