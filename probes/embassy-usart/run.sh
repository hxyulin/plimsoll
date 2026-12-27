#!/bin/sh
# Build a standalone Rust Thumb image without changing the host target.
set -eu
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
probe=$PWD/probes/embassy-usart
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-embassy.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/runner"

rustc --version
build() {
    image="$work/runner/$1-$2.bin"
    vector=55
    handler=USART3
    if [ "$1" = dbus ]; then
        vector=69
        handler=UART5
    fi
    CARGO_PROFILE_RELEASE_OPT_LEVEL=$2 cargo rustc --manifest-path "$probe/Cargo.toml" \
        --features "$3" \
        --locked --release --target thumbv7em-none-eabihf -- -C link-arg="-T$probe/probe.ld" \
        -C link-arg="--defsym=serial_vector=$vector" -C link-arg="--defsym=serial_handler=$handler" \
        -C link-arg=--oformat=binary --emit="link=$image"
    shasum -a 256 "$image"
}
for opt in s 3; do
    build usart "$opt" ""
    build dbus "$opt" dbus
    build duplex "$opt" duplex
    build tx-dma "$opt" tx-dma
done
cp "$probe/dbus.rs" "$work/runner/"
sh probes/keel/run.sh "$probe" "$work"
