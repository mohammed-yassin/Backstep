#!/usr/bin/env bash
# Fetch the STM32CubeF4 sources the CubeIDE example builds against
# (examples/stm32cubeide-nucleo-f411re): ST's HAL driver, CMSIS device
# and CMSIS core repositories, at pinned releases, checked by commit.
# They are not part of this repository (ST's BSD-3-Clause and Apache-2.0
# licences; about 75 MB).
#
# Usage: scripts/fetch-stm32cube.sh [dir]   (default ~/.cache/backstep/stm32cube)
# Prints the directory. Does nothing for a repository already there at
# the right commit.
#
# SPDX-License-Identifier: MIT
set -euo pipefail

dir="${1:-${HOME}/.cache/backstep/stm32cube}"
mkdir -p "$dir"

fetch() { # name tag commit
    local name=$1 tag=$2 commit=$3 path="$dir/$1"
    if [ -d "$path/.git" ] && [ "$(git -C "$path" rev-parse HEAD)" = "$commit" ]; then
        return
    fi
    rm -rf -- "$path"
    git -c advice.detachedHead=false clone -q --depth 1 --branch "$tag" \
        "https://github.com/STMicroelectronics/$name.git" "$path"
    local got
    got="$(git -C "$path" rev-parse HEAD)"
    if [ "$got" != "$commit" ]; then
        echo "fetch-stm32cube: $name $tag is $got, expected $commit" >&2
        exit 1
    fi
}

fetch stm32f4xx_hal_driver v1.8.6 6ef30cf0ef6cc29ad518f37b9e6de89b6b815f90
fetch cmsis_device_f4 v2.6.9 3b64b7b0b546cefe84f13c65508126eea58b97d8
fetch cmsis_core v5.9.0_20250520 b7487de1303e2eb77c402432e368691e9dcfb5f0
echo "$dir"
