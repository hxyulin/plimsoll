#!/bin/sh
set -eu
: "${KEEL:?Set KEEL to a checkout supporting SystemException and Cpu::ipsr}"
probe=$PWD/probes/interrupts
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-interrupts.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"
sh probes/st-gpio/sources.sh "$work"
cmsis=$work/Drivers/CMSIS
arm-none-eabi-gcc --version
for opt in O0 O2; do
    image=$work/runner/probe-$opt
    arm-none-eabi-gcc -mcpu=cortex-m7 -mthumb "-$opt" -ffreestanding -nostdlib \
        -DSTM32H723xx -Wall -Wextra -Werror -I"$cmsis/Include" \
        -I"$cmsis/Device/ST/STM32H7xx/Include" -T "$probe/probe.ld" \
        "$probe/start.S" "$probe/probe.c" -o "$image.elf"
    arm-none-eabi-objcopy -O binary -j .text "$image.elf" "$image.bin"
    shasum -a 256 "$image.bin"
done
sh probes/keel/run.sh "$probe" "$work"
