#!/bin/sh
set -eu

cd "$(dirname "$0")/.."
cargo fmt --all -- --check
rustfmt --check probes/st-gpio/driver.rs proofs/gpio.rs
cargo clippy --workspace --locked --all-targets --all-features -- -D warnings
cargo test --workspace --locked --all-features
cargo build --workspace --locked --release --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --workspace --locked --all-features --no-deps
cargo tree --workspace --locked --duplicates
