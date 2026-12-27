# Embassy GPIO replay

The [Rust guest](guest.rs) exercises [Embassy's GPIO Flex implementation][flex] on STM32H723VG.
The [host test](driver.rs) and the [ST HAL probe](../st-gpio/README.md) use the same
[Keel adapter](../keel/gpio.rs) and [GPIO model](../../crates/plimsoll/README.md).
Each test computes its own expectations from the requested operations.

## Running it

Use the workspace's pinned Rust toolchain with the `thumbv7em-none-eabihf` target installed.
Set `KEEL` to a [Keel][keel] checkout containing `crates/keel-thumb-interp` with
`Cpu::step_with_bus`. From the repository root run one of these commands.

```sh
KEEL=/path/to/keel just embassy-gpio
KEEL=/path/to/keel sh probes/embassy-gpio/run.sh
```

The [runner](run.sh) builds the [standalone guest crate](Cargo.toml) with stable rustc,
`embassy-stm32` 0.6.0 and its [locked dependencies](Cargo.lock). The release profile uses
LTO and one codegen unit. The Rust linker emits a raw image using the [linker script](probe.ld).
The script prints the compiler version and the image's SHA-256 digest. It needs `shasum`.
Only the separate ST check needs a C compiler and STM32CubeH7 sources.

## Scope

The simulated CPU starts at `probe` at 0x08000000 with a private 1 KiB DTCM stack.
GPIOD at 0x58020C00 is already clocked ([RM0468 Rev 3 Table 7][rm]). A fresh guest takes
exclusive ownership of the four pin tokens once. Flex can change the output latch before
enabling the pin driver. The test stops before dropping the pins. Clock setup, pin mode,
physical levels, HAL initialization, interrupts and concurrent writers are outside the run.
This is a simulator-only image without a reset vector. Never flash it.

Starting from each possible 16-bit latch, the guest sets PD0, clears PD15, then toggles
PD3, PD12, PD0 and PD15 in order. Each operation must issue one 32-bit BSRR store.
The host checks the entire latch after all six individual writes. The values after writes
1, 2, 4 and 6 correspond to the four ST operations. The two intermediate states matter
because Embassy changes the pins individually. The pair of toggles is not atomic.

A successful run reaches breakpoint 42 within 512 instructions. Panics execute an
undefined instruction. Unsupported instructions, unmapped memory, budget exhaustion
and any mismatch in the write sequence fail the replay.

[flex]:
  https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-stm32/src/gpio.rs#L196-L248
[keel]: https://github.com/hxyulin/keel
[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=134
