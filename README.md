# Plimsoll

Plimsoll is a Rust workspace for testing firmware drivers against independently specified device
models. The first target is the STM32H723. The name comes from the load line on a ship.

The first working model is the **STM32H723 GPIO output latch**. You can test it directly,
prove the set/reset rule with Kani, or execute ST's compiled GPIO driver through Keel.
The host library has no external dependencies.

## Local checks

With Rust available through rustup, run these commands from the repository root.

```sh
cargo test --locked --workspace
sh ci/check.sh
```

The check script runs formatting, Clippy, tests, a release build, documentation and a dependency
report. The host build needs no board, vendor SDK, firmware repository or CPU interpreter.
The repository pins the compiler and commits the lockfile.

If you use Just, run `just test`, `just fmt` or `just ci`. Optional repository checks run with
`prek run --all-files`.

## GPIO checks

| Command | Scope |
|---|---|
| `cargo test --locked --test gpio` | Register behavior, byte lanes, conflict priority and rejected accesses |
| `just prove-gpio` | All initial latch values, all 32-bit set/reset words and every pin, using standalone Kani |
| `KEEL=/path/to/keel just hal-gpio` | The STM32CubeH7 GPIO driver at two optimization levels, starting from every latch value |

The optional [HAL probe](probes/st-gpio/README.md) needs an Arm GNU toolchain and a local
Keel checkout with Thumb support. It downloads pinned ST sources unless you supply a local
SDK. Only the register tests run in the default CI job. The [device documentation][gpio]
lists the model assumptions and proof boundary.

[gpio]: crates/plimsoll/README.md

## How it fits together

A register test supplies a documented sequence of reads, writes and external events.
A CPU adapter can supply the same operations from a compiled guest. Both paths use the
same device implementation. The expected observations come from the device specification.

Start with the [device library](crates/plimsoll). The [verification plan](docs/verification.md)
describes how to add a model, compare drivers and distinguish a simulated result from a
hardware measurement.
