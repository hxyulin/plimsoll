# Plimsoll

Plimsoll is a Rust workspace for testing firmware drivers against independently specified device
models. The first target is the STM32H723. The name comes from the load line on a ship.

The initial workspace contains the host build and [verification plan](docs/verification.md).
Device coverage starts with the first executable conformance test.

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

## How it fits together

A register test supplies a documented sequence of reads, writes and external events.
A CPU adapter can supply the same operations from a compiled guest. Both paths use the
same device implementation. The expected observations come from the device specification.

Start with the [device library](crates/plimsoll). The [verification plan](docs/verification.md)
describes how to add a model, compare drivers and distinguish a simulated result from a
hardware measurement.
