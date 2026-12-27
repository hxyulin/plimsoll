# Rust integer leaf on Thumb

[The same Rust function](latch.rs) computes the effect of a GPIO BSRR write with two
`u32` arguments and a `u32` result. The [test](driver.rs) compares each binary with the
[GPIO model](../../crates/plimsoll/README.md) on all 65,536 starting latch values and six
words. These cover no change, setting or resetting all pins, alternating directions, a
set/reset conflict and a mixed mask. This checks 393,216 cases per compiler. The model's
[separate proof](../../proofs/gpio.rs) covers all 32-bit words.

## Requirements

Use [Flux](https://github.com/hxyulin/flux-lang/tree/feat/keel-thumb2) with
`fluxc build --target thumbv7em-none-eabi`. Build the compiler in the Flux checkout
with `cargo build --locked --release -p flux-cli --bin fluxc`. Use the same
[Keel](https://github.com/hxyulin/keel) revision for the interpreter.

Install the `thumbv7em-none-eabihf` Rust target for the pinned host compiler.
Put Arm GNU `objdump` and `objcopy` on PATH. From the Plimsoll root run

```sh
FLUX=/path/to/flux-lang KEEL=/path/to/keel just flux-thumb
```

## Boundary

- Stock rustc builds a `no_std` library at optimization level 2 with aborting panics.
- Flux compiles the same `no_std` source directly to a Thumb object with `--emit obj`.
  The function uses only integer arguments and results shared by both Arm procedure call
  variants. It has no floating-point values, pointers, data references or external calls.
- Each text section must start at the function and contain no relocations. A Thumb stub
  calls it with R0 and R1, a fresh 1 KiB stack and a 512-instruction limit. The test checks
  the return marker, restored stack pointer and complete 32-bit result.

Pointer layout, dependencies, interrupts and MMIO need separate checks. Both binaries use
the same interpreter, so a shared execution error can escape detection.
