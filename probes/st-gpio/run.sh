#!/bin/sh
# Invoke from the workspace root. Keep the host workspace independent of the local CPU engine.
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
test -f "$KEEL/crates/keel-thumb-interp/Cargo.toml" || {
    echo "No keel-thumb-interp crate under $KEEL" >&2
    exit 1
}
arm-none-eabi-gcc --version
probe=$PWD/probes/st-gpio
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-gpio.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"
ln -s "$(cd "$KEEL" && pwd)" "$work/keel"
ln -s "$PWD" "$work/plimsoll"
cp "$probe/Cargo.toml.in" "$work/runner/Cargo.toml"
cp "$probe/Cargo.lock" "$probe/driver.rs" "$work/runner/"

# STM32CubeH7 v1.12.1 and its two submodule revisions. Compile only the checked files.
cube=STM32CubeH7/f5c0b7a2b1f6eb26fde150f72edb2d7deb647066
hal=stm32h7xx-hal-driver/57ed86b4c358e2333a71fd895b17f1ccdb68739e
device=cmsis-device-h7/e8d40ae6e2fa06afe5b46d24756f141b363342a7
while read -r _ path; do
    mkdir -p "$work/${path%/*}"
    if [ -n "${STM32CUBE_H7:-}" ]; then
        cp "$STM32CUBE_H7/$path" "$work/$path"
    else
        case "$path" in
            Drivers/STM32H7xx_HAL_Driver/*) src=$hal/${path#Drivers/STM32H7xx_HAL_Driver/} ;;
            Drivers/CMSIS/Device/ST/STM32H7xx/*)
                src=$device/${path#Drivers/CMSIS/Device/ST/STM32H7xx/} ;;
            Drivers/CMSIS/Include/*) src=$cube/$path ;;
            *) echo "Unknown STM32CubeH7 path $path" >&2; exit 1 ;;
        esac
        curl --fail --silent --show-error --location --retry 2 --max-time 60 \
            "https://raw.githubusercontent.com/STMicroelectronics/$src" -o "$work/$path"
    fi
done < "$probe/sources.sha256"
(cd "$work" && shasum -a 256 -c "$probe/sources.sha256")

drivers=$work/Drivers
for opt in O0 O2; do
    image=$work/runner/probe-$opt
    arm-none-eabi-gcc -mcpu=cortex-m7 -mthumb "-$opt" -ffunction-sections -fdata-sections \
        -nostdlib -DSTM32H723xx -Wall -Wextra -Werror -I"$probe" \
        -I"$drivers/STM32H7xx_HAL_Driver/Inc" -I"$drivers/CMSIS/Include" \
        -I"$drivers/CMSIS/Device/ST/STM32H7xx/Include" \
        -Wl,--gc-sections -T "$probe/probe.ld" "$probe/probe.c" \
        "$drivers/STM32H7xx_HAL_Driver/Src/stm32h7xx_hal_gpio.c" -o "$image.elf"
    arm-none-eabi-objcopy -O binary -j .text "$image.elf" "$image.bin"
    shasum -a 256 "$image.bin"
done
cargo test --manifest-path "$work/runner/Cargo.toml" --locked --release --test driver -- --nocapture
