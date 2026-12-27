#!/bin/sh
# Build a standalone Rust Thumb image without changing the host target.
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
probe=$PWD/probes/embassy-can
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-embassy.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"

rustc --version
for opt in s 3; do
    image="$work/runner/can-$opt.bin"
    CARGO_PROFILE_RELEASE_OPT_LEVEL=$opt cargo rustc --manifest-path "$probe/Cargo.toml" \
        --locked --release --target thumbv7em-none-eabihf -- -C link-arg="-T$probe/probe.ld" \
        --emit="link=$work/guest.elf"
    arm-none-eabi-objcopy -O binary "$work/guest.elf" "$image"
    shasum -a 256 "$image"
done
sh probes/keel/run.sh "$probe" "$work"
