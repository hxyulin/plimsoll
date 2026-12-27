set quiet

[default]
help:
    just --list

# Format Rust sources.
fmt:
    cargo fmt --all
    rustfmt probes/*/*.rs proofs/*.rs

# Run device tests and documentation examples without a guest image.
test:
    cargo test --workspace --locked --all-features

# Run the same checks as continuous integration.
ci:
    sh ci/check.sh

# Prove the word-wide GPIO set/reset rule without building a guest.
prove-gpio:
    just _prove gpio

# Prove GPIOD startup and reset across clock delays and pin selections.
prove-gpiod:
    just _prove gpiod

# Prove one TIM2 edge for every valid 32-bit count, reload and channel 1 compare.
prove-tim2:
    just _prove tim2

# Prove the TX bits and DE window for one or two contiguous 8N1 frames.
prove-usart:
    just _prove usart

# Prove how a dominant gap affects FDCAN recovery.
prove-fdcan:
    just _prove fdcan

_prove model:
    #!/bin/sh
    set -eu
    tmp=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-proof.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    RUSTFLAGS=--edition=2024 kani --target-dir "$tmp" --output-format terse proofs/{{model}}.rs

# Execute the STM32CubeH7 GPIO driver with a local Keel checkout.
hal-gpio:
    sh probes/st-gpio/run.sh

# Exercise GPIOD clock enable, reset and pin configuration using STM32CubeH7.
hal-gpio-startup:
    sh probes/st-gpio-startup/run.sh

# Run one volatile GPIO startup sequence compiled with both Flux and stock rustc.
flux-gpio-startup:
    sh probes/flux-gpio-startup/run.sh

# Run Embassy GPIO through the same Keel adapter.
embassy-gpio:
    sh probes/embassy-gpio/run.sh

# Check Keel-assembled arithmetic against Rattle's Lean definitions.
rattle-x86:
    sh probes/rattle-x86/run.sh

# Compare a fixed-width Rust function through stock rustc and Flux plus Keel.
flux-thumb:
    sh probes/flux-thumb/run.sh
