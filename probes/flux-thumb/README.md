# Rust integer leaf on Thumb

[The same Rust function](latch.rs) computes the effect of a GPIO BSRR write with two
`u32` arguments and a `u32` result. The [test](driver.rs) compares each binary with the
[GPIO model](../../crates/plimsoll/README.md) on all 65,536 starting latch values and six
words. These cover no change, setting or resetting all pins, alternating directions, a
set/reset conflict and a mixed mask. This checks 393,216 cases per compiler. The model's
[separate proof](../../proofs/gpio.rs) covers all 32-bit words.

## Requirements

Use [Flux](https://github.com/hxyulin/flux-lang) with its Keel pin updated for Thumb,
including support for the `BlockCall::cold` field and the new target in exhaustive matches.
Use the same [Keel](https://github.com/hxyulin/keel) revision for the interpreter.
Run `cargo fetch --locked` in Flux first. The runner copies its lockfile and reads its
Keel dependency declarations to build a temporary emitter offline. It leaves both
checkouts unchanged.

Install the `thumbv7em-none-eabihf` Rust target for the pinned host compiler.
Put Arm GNU `objdump` and `objcopy` on PATH. From the Plimsoll root run

```sh
FLUX=/path/to/flux-lang KEEL=/path/to/keel just flux-thumb
```

## Boundary

- Stock rustc builds a `no_std` library at optimization level 2 with aborting panics.
- The [Flux adapter](compile.rs) adds a hosted entry point to reach the same function.
  It lowers the source through Flux HIR, type checking and MIR, then extracts only the
  exported leaf. Keel verifies this IR with its ILP32 layout and assembles it for
  `thumbv7em-none-eabi`. This procedure is specific to the fixture. It relies on integer
  arguments shared by both Arm procedure call variants and has no floating-point values,
  pointers, data references, external calls or unwinding.
- Each text section must start at the function and contain no relocations. A Thumb stub
  calls it with R0 and R1, a fresh 1 KiB stack and a 512-instruction limit. The test checks
  the return marker, restored stack pointer and complete 32-bit result.

This is a compiler experiment. Full Flux target selection, pointer layout, dependencies,
interrupts and MMIO need their own checks. Both binaries use the same interpreter, so a
shared execution error can escape detection.
