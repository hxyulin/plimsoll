#!/bin/sh
set -eu
: "${FLUX:?Set FLUX to a Flux checkout with a release build of fluxc}"
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-startup.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"
source_file=probes/flux-gpio-startup/startup.rs

"$FLUX/target/release/fluxc" build --target thumbv7em-none-eabi --entry startup \
    "$source_file" -o "$work/flux.elf"

# Match the call and return marker in the Flux entry stub.
rustc --crate-type=lib --target thumbv7em-none-eabihf --edition=2024 -C opt-level=2 \
    -C panic=abort --emit=obj -o "$work/stock.o" "$source_file"
arm-none-eabi-gcc -mcpu=cortex-m7 -mthumb -nostdlib -T probes/st-gpio/probe.ld \
    -o "$work/rustc.elf" "$work/stock.o" -x assembler - <<'ASM'
.syntax unified
.thumb
.section .text.probe,"ax"
.global probe
.thumb_func
probe:
    bl startup
    bkpt #42
.section .note.GNU-stack,"",%progbits
ASM

for compiler in flux rustc; do
    image="$work/$compiler.elf"
    arm-none-eabi-objdump -f "$image" | grep -q 'start address 0x08000001$'
    arm-none-eabi-objcopy -O binary -j .text "$image" "$work/runner/$compiler.bin"
    test -s "$work/runner/$compiler.bin"
done
PLIMSOLL_STARTUP=rust sh probes/keel/run.sh "$PWD/probes/st-gpio-startup" "$work"
