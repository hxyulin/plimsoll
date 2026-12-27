#!/bin/sh
# Build a standalone Rust Thumb image without changing the host target.
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
probe=$PWD/probes/embassy-peripherals
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-embassy.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"

rustc --version
for opt in s 3; do
    image="$work/runner/peripherals-$opt.bin"
    CARGO_PROFILE_RELEASE_OPT_LEVEL=$opt cargo rustc --manifest-path "$probe/Cargo.toml" \
        --locked --release --target thumbv7em-none-eabihf -- -C link-arg="-T$probe/probe.ld" \
        --emit="link=$work/guest.elf"
    if command -v arm-none-eabi-objcopy >/dev/null; then
        arm-none-eabi-objcopy -O binary "$work/guest.elf" "$image"
    else
        host=$(rustc -vV | sed -n 's/^host: //p')
        sysroot=$(rustc --print sysroot)
        objcopy="$sysroot/lib/rustlib/$host/bin/rust-objcopy"
        DYLD_LIBRARY_PATH="$sysroot/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}" \
            LD_LIBRARY_PATH="$sysroot/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
            "$objcopy" -O binary "$work/guest.elf" "$image"
    fi
    shasum -a 256 "$image"
done
sh probes/keel/run.sh "$probe" "$work"
