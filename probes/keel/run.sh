#!/bin/sh
# The caller owns the temporary directory containing the guest binaries.
set -eu
probe=$1
work=$2
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
test -f "$KEEL/crates/keel-thumb-interp/Cargo.toml" || {
    echo "No keel-thumb-interp crate under $KEEL" >&2
    exit 1
}
ln -s "$(cd "$KEEL" && pwd)" "$work/keel"
ln -s "$PWD" "$work/plimsoll"
cp "probes/keel/Cargo.toml.in" "$work/runner/Cargo.toml"
cp probes/keel/Cargo.lock probes/keel/gpio.rs "$probe/driver.rs" "$work/runner/"

cargo test --manifest-path "$work/runner/Cargo.toml" --locked --release --test driver -- --nocapture
