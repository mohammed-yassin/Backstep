#!/usr/bin/env bash
# Remake the quick start's files (examples/quickstart): build the overrun
# demo with its debug information relative to the repository, record it on
# QEMU, and copy the firmware and its recording there. Run it after a
# change to the demo, the recorder or the recording format;
# scripts/quickstart-test.py checks that the committed files still agree
# with the source.
#
# SPDX-License-Identifier: MIT
set -euo pipefail
root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
make -s -C "$root/firmware" quickstart
work="$(mktemp -d)"
trap 'rm -r "$work"' EXIT
(cd "$work" && timeout 120 qemu-system-arm -machine mps2-an386 -cpu cortex-m4 -nographic -monitor none \
    -serial null -semihosting-config enable=on,target=native -icount shift=0 \
    -kernel "$root/firmware/build/quickstart/demo_overrun.elf")
cp "$root/firmware/build/quickstart/demo_overrun.elf" "$root/examples/quickstart/firmware.elf"
cp "$work/recording.bsr" "$root/examples/quickstart/crash.bsr"
ls -l "$root/examples/quickstart"
