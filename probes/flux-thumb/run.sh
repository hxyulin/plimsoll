#!/bin/sh
set -eu
: "${FLUX:?Set FLUX to a Flux checkout pinned to a Thumb-capable Keel}"
: "${KEEL:?Set KEEL to a checkout containing crates/keel-thumb-interp}"
probe=$PWD/probes/flux-thumb
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-flux.XXXXXXXX")
trap 'rm -rf "$work"' EXIT
mkdir "$work/compiler" "$work/runner"
ln -s "$(cd "$FLUX" && pwd)" "$work/flux"
cp "$probe/compile.rs" "$probe/latch.rs" "$FLUX/Cargo.lock" "$work/compiler/"
cp "$probe/Cargo.toml.in" "$work/compiler/Cargo.toml"
# Both the Flux dependency and the leaf emitter must use the same Keel IR types.
grep -E '^keel-(asm|codegen|ir) = ' "$FLUX/Cargo.toml" >> "$work/compiler/Cargo.toml"
(
    cd "$work/compiler"
    cargo run --offline --bin compile
)
rustc --version
{ echo '#![no_std]'; cat "$probe/latch.rs"; } > "$work/stock.rs"
rustc --crate-type=lib --target thumbv7em-none-eabihf --edition=2024 -C opt-level=2 \
    -C panic=abort --emit=obj -o "$work/compiler/rustc.o" "$work/stock.rs"

# A single, self-contained function starts at offset zero in each selected section.
extract_leaf() {
    obj="$work/compiler/$1.o"
    arm-none-eabi-objdump -r -j "$2" "$obj" > "$work/relocs"
    if grep -q 'RELOCATION RECORDS' "$work/relocs"; then
        echo "Unexpected relocation in $1 $2" >&2
        exit 1
    fi
    arm-none-eabi-objdump -t "$obj" | awk -v section="$2" \
        '$1 == "00000000" && $4 == section && $NF == "latch" { found = 1 } END { exit !found }'
    arm-none-eabi-objcopy -O binary -j "$2" "$obj" "$work/runner/$1.bin"
    test -s "$work/runner/$1.bin"
}
extract_leaf rustc .text.latch
extract_leaf flux .text
sh probes/keel/run.sh "$probe" "$work"
