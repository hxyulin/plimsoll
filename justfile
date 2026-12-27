set quiet

[default]
help:
    just --list

# Format Rust sources.
fmt:
    cargo fmt --all
    rustfmt probes/st-gpio/driver.rs proofs/gpio.rs

# Run device tests and documentation examples without a guest image.
test:
    cargo test --workspace --locked --all-features

# Run the same checks as continuous integration.
ci:
    sh ci/check.sh

# Prove the word-wide GPIO set/reset rule without building a guest.
prove-gpio:
    #!/bin/sh
    set -eu
    tmp=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-proof.XXXXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    RUSTFLAGS=--edition=2024 kani --target-dir "$tmp" --output-format terse proofs/gpio.rs

# Execute the STM32CubeH7 GPIO driver with a local Keel checkout.
hal-gpio:
    sh probes/st-gpio/run.sh
