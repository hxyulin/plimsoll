#!/bin/sh
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
probe=$PWD/probes/hw-conformance
work=$(mktemp -d "${RAMTMP:-/tmp}/hw-conformance.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"

# The shared Keel test runner starts in its temporary crate.
absolute() {
    case "$1" in
        /*) printf '%s\n' "$1" ;;
        *) printf '%s/%s\n' "$PWD" "$1" ;;
    esac
}
unset HW_DIFF HW_DUMP
elf=
save=
while [ "$#" -gt 0 ]; do
    case "$1" in
        --diff) HW_DIFF=$(absolute "$2"); export HW_DIFF ;;
        --dump) HW_DUMP=$(absolute "$2"); export HW_DUMP ;;
        --elf) elf=$2 ;;
        --save-elf) save=$2 ;;
        *) echo "expected --diff FILE, --dump FILE, --elf FILE or --save-elf FILE" >&2; exit 2 ;;
    esac
    shift 2
done
rustc --version
if [ -z "$elf" ]; then
    elf="$work/guest.elf"
    cargo rustc --manifest-path "$probe/Cargo.toml" --locked --release \
        --target thumbv7em-none-eabihf -- -C link-arg="-T$probe/probe.ld" --emit="link=$elf"
fi
if command -v arm-none-eabi-objcopy >/dev/null; then
    arm-none-eabi-objcopy -O binary "$elf" "$work/runner/guest.bin"
else
    host=$(rustc -vV | sed -n 's/^host: //p')
    sysroot=$(rustc --print sysroot)
    objcopy="$sysroot/lib/rustlib/$host/bin/rust-objcopy"
    DYLD_LIBRARY_PATH="$sysroot/lib${DYLD_LIBRARY_PATH:+:$DYLD_LIBRARY_PATH}" \
        LD_LIBRARY_PATH="$sysroot/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
        "$objcopy" -O binary "$elf" "$work/runner/guest.bin"
fi
shasum -a 256 "$elf" "$work/runner/guest.bin"
sh probes/keel/run.sh "$probe" "$work"
if [ -n "$save" ]; then
    cp "$elf" "$save"
fi
