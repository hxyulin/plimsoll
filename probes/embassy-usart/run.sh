#!/bin/sh
# Build a standalone Rust Thumb image without changing the host target.
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
probe=$PWD/probes/embassy-usart
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-embassy.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"

rustc --version
for opt in s 3; do
    image="$work/runner/usart-$opt.bin"
    CARGO_PROFILE_RELEASE_OPT_LEVEL=$opt cargo rustc --manifest-path "$probe/Cargo.toml" \
        --locked --release --target thumbv7em-none-eabihf -- -C link-arg="-T$probe/probe.ld" \
        -C link-arg=--oformat=binary --emit="link=$image"
    shasum -a 256 "$image"
done
sh probes/keel/run.sh "$probe" "$work"
