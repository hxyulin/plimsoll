# STM32CubeH7 GPIOD startup replay

Run from the workspace root with the [same prerequisites and pinned inputs][latch]
as the ST output latch probe.

```sh
KEEL=/path/to/keel just hal-gpio-startup
KEEL=/path/to/keel nix shell nixpkgs#gcc-arm-embedded -c just hal-gpio-startup
```

The [shared build](../st-gpio/run.sh) verifies the 16 [pinned files][sources] from
STM32CubeH7 v1.12.1, including the [RCC macros][rcc] and [GPIO implementation][hal].
Set `STM32CUBE_H7` to a matching local checkout to skip downloads. It reports the compiler
version and binary hashes. Arm GNU GCC 15.3.1 was tested with `-mcpu=cortex-m7 -mthumb`
at both `-O0` and `-O2` without LTO.

## Startup scenario

[Keel](../keel/gpio.rs) enters the [C probe](probe.c) at 0x08000000 with a fresh 1 KiB
DTCM stack. [GPIOD][port] starts in its reset configuration with its clock off and reset
deasserted. D3 is already in DRun. The [test](driver.rs) checks the following effects.

1. Enable GPIOD and read back RCC_AHB4ENR. The probe then reads GPIOD_MODER once.
   [RM0468 Rev 3 §8.5.10][gate] uses RCC readback to drain the write buffer. Its dummy
   peripheral read takes at least two clocks, covering the maximum enable delay. The
   adapter supplies two AHB4 periods during that read. It assigns no other elapsed time.
2. Set PD15 in the output latch, assert GPIODRST and release it. The latch must be clear.
3. Preload PD3 high before configuring it for high-speed push-pull output without pulls.
   The test checks after each store that the GPIO buffer never drives PD3 low.
4. Configure PD12 for AF2 with medium speed, push-pull and pull-down. [DS13313 Rev 5
   Tables 7–8][ds] place PD3 and PD12 on LQFP100 pins 84 and 59. PD12 AF2 selects TIM4_CH1.
5. Reach breakpoint 42 within 4,096 instructions. Check all modeled configuration fields,
   the latch, both RCC bits and the final PD3 drive.

A failed access, unsupported instruction or exhausted budget fails the replay. This trace
excludes domain wakeup, CPU timing, startup code, TIM4 output and electrical behavior.
The settling interval is an explicit test input. There is no hardware comparison.

[latch]: ../st-gpio/README.md
[sources]: ../st-gpio/sources.sha256
[rcc]:
  https://github.com/STMicroelectronics/stm32h7xx-hal-driver/blob/57ed86b4c358e2333a71fd895b17f1ccdb68739e/Inc/stm32h7xx_hal_rcc.h#L1447-L1453
[hal]:
  https://github.com/STMicroelectronics/stm32h7xx-hal-driver/blob/57ed86b4c358e2333a71fd895b17f1ccdb68739e/Src/stm32h7xx_hal_gpio.c#L165
[port]: ../../crates/plimsoll/README.md#stm32h723-gpiod-startup
[gate]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=353
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf#page=57
