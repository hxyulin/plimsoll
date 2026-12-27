#!/bin/sh
set -eu
work=$1
common=$PWD/probes/st-gpio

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
done < "$common/sources.sha256"
(cd "$work" && shasum -a 256 -c "$common/sources.sha256")
