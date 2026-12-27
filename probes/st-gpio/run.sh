#!/bin/sh
# Invoke from the workspace root. Keep the host workspace independent of the local CPU engine.
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
arm-none-eabi-gcc --version
common=$PWD/probes/st-gpio
probe=${1:-$common}
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-gpio.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"

sh "$common/sources.sh" "$work"

drivers=$work/Drivers
for opt in O0 O2; do
    image=$work/runner/probe-$opt
    arm-none-eabi-gcc -mcpu=cortex-m7 -mthumb "-$opt" -ffunction-sections -fdata-sections \
        -nostdlib -DSTM32H723xx -Wall -Wextra -Werror -I"$common" \
        -I"$drivers/STM32H7xx_HAL_Driver/Inc" -I"$drivers/CMSIS/Include" \
        -I"$drivers/CMSIS/Device/ST/STM32H7xx/Include" \
        -Wl,--gc-sections -T "$common/probe.ld" "$probe/probe.c" \
        "$drivers/STM32H7xx_HAL_Driver/Src/stm32h7xx_hal_gpio.c" -o "$image.elf"
    arm-none-eabi-objcopy -O binary -j .text "$image.elf" "$image.bin"
    shasum -a 256 "$image.bin"
done
sh probes/keel/run.sh "$probe" "$work"
