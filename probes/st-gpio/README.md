# STM32CubeH7 GPIO replay

The [C probe](probe.c) calls the unmodified [STM32H7 HAL GPIO implementation][driver].
The [Keel adapter](../keel/gpio.rs) executes the Thumb instructions and routes GPIOD
transactions to the same [output latch](../../crates/plimsoll/README.md) used by the
register tests. This [host test](driver.rs) checks all four effects independently of the
[Embassy probe](../embassy-gpio/README.md).

## Running it

Use a local [Keel][keel] checkout containing `crates/keel-thumb-interp` with `Cpu::step_with_bus`.
The runner also needs Rust, Arm GNU GCC, `arm-none-eabi-objcopy`, `shasum` and either curl
or an existing STM32CubeH7 checkout.

From the repository root, run one of these commands.

```sh
KEEL=/path/to/keel just hal-gpio
KEEL=/path/to/keel nix shell nixpkgs#gcc-arm-embedded -c just hal-gpio
```

Without Just, run `KEEL=/path/to/keel sh probes/st-gpio/run.sh`. The runner downloads
only the 16 files listed in [sources.sha256](sources.sha256). It verifies their checksums
before compilation. Set `STM32CUBE_H7` to the root of [STM32CubeH7 v1.12.1][cube] with
the HAL and CMSIS device submodules populated to use local sources. The same checksums
apply. To run offline, cache the runner's locked Rust dependencies and set
`CARGO_NET_OFFLINE=true` as well.

The [runner](run.sh) builds outside the host workspace. The [manifest](../keel/Cargo.toml.in)
links the two local checkouts through a temporary directory. The HAL, [device][device]
and [core][core] files follow the revisions in the same Cube release. Nothing from the SDK
is installed, patched or committed. The command reports the GCC version and image hashes.

## Observations

Arm GNU GCC compiles the driver and probe as separate translation units at `-O0` and `-O2`
without LTO. The [linker script](probe.ld) places the entry at 0x08000000. Each run starts
at that entry with an empty 1 KiB DTCM stack and a clocked GPIOD port at 0x58020C00
([RM0468 Rev 3, memory map and Table 7][rm]). Only executable code, constants, stack and
the two GPIO registers are mapped. The run must reach breakpoint 42 within 512 instructions.

For each initial latch from 0x0000 through 0xFFFF, check all four consecutive effects.

1. Set PD0.
2. Reset PD15.
3. Toggle PD3 and PD12 together.
4. Toggle PD0 and PD15 together.

Each call must issue one 32-bit BSRR store. The test checks the complete latch after each
store, including all unrelated pins. A toggle also reads ODR. Interleaving another writer
between its read and write is outside this test. The guest supplies no interrupts, startup
code, pin configuration or clock setup. This is a bounded replay of these calls. It makes
no claim about all HAL inputs or timings.

[driver]:
  https://github.com/STMicroelectronics/stm32h7xx-hal-driver/blob/57ed86b4c358e2333a71fd895b17f1ccdb68739e/Src/stm32h7xx_hal_gpio.c#L423-L457
[cube]: https://github.com/STMicroelectronics/STM32CubeH7/tree/v1.12.1
[device]:
  https://github.com/STMicroelectronics/cmsis-device-h7/tree/e8d40ae6e2fa06afe5b46d24756f141b363342a7
[core]:
  https://github.com/STMicroelectronics/STM32CubeH7/tree/f5c0b7a2b1f6eb26fde150f72edb2d7deb647066/Drivers/CMSIS
[keel]: https://github.com/hxyulin/keel
[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=134
