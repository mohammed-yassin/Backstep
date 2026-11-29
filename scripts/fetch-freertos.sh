#!/usr/bin/env bash
# Fetch the FreeRTOS kernel the RTOS tests build against (M8), at a pinned
# release, checked by commit. It is not part of this repository (MIT).
#
# Usage: scripts/fetch-freertos.sh [dir]   (default ~/.cache/backstep/freertos-kernel)
# Prints the directory. Does nothing if it is already there at the right
# commit.
#
# SPDX-License-Identifier: MIT
set -euo pipefail

dir="${1:-${HOME}/.cache/backstep/freertos-kernel}"
tag=V11.1.0
commit=dbf70559b27d39c1fdb68dfb9a32140b6a6777a0

if [ ! -d "$dir/.git" ] || [ "$(git -C "$dir" rev-parse HEAD)" != "$commit" ]; then
    rm -rf -- "$dir"
    mkdir -p "$(dirname "$dir")"
    git -c advice.detachedHead=false clone -q --depth 1 --branch "$tag" \
        https://github.com/FreeRTOS/FreeRTOS-Kernel.git "$dir"
    got="$(git -C "$dir" rev-parse HEAD)"
    if [ "$got" != "$commit" ]; then
        echo "fetch-freertos: $tag is $got, expected $commit" >&2
        exit 1
    fi
fi
echo "$dir"
