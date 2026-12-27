set quiet

[default]
help:
    just --list

# Format Rust sources.
fmt:
    cargo fmt --all

# Run device tests and documentation examples without a guest image.
test:
    cargo test --workspace --locked --all-features

# Run the same checks as continuous integration.
ci:
    sh ci/check.sh
