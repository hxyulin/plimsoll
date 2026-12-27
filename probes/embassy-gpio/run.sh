#!/bin/sh
# Build a standalone Rust Thumb image without changing the host target.
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
probe=$PWD/probes/embassy-gpio
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-embassy.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"

rustc --version
cargo rustc --manifest-path "$probe/Cargo.toml" --locked --release \
    --target thumbv7em-none-eabihf -- -C link-arg="-T$probe/probe.ld" \
    -C link-arg=--oformat=binary --emit="link=$work/runner/embassy.bin"
shasum -a 256 "$work/runner/embassy.bin"
sh probes/keel/run.sh "$probe" "$work"
