#!/bin/sh
set -eu

case "$(uname -s)/$(uname -m)" in
    Darwin/arm64|Darwin/x86_64) set -- -arch x86_64 ;;
    Linux/x86_64) set -- ;;
    *) echo "Requires x86-64 Linux or macOS with x86-64 execution support" >&2; exit 1 ;;
esac
: "${KEEL:?Set KEEL to a checkout with a release build of the keel CLI}"
keel=$KEEL/target/release/keel
test -x "$keel" || { echo "Missing Keel CLI at $keel" >&2; exit 1; }
probe=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d "${RAMTMP:-${TMPDIR:-/tmp}}/plimsoll-x86.XXXXXXXX")
trap 'rm -rf "$work"' EXIT

# The model's Linux process runner is unnecessary for its scalar operations.
ref=3237c1496bb7566637d2bacf51c67d8c984d4e56
src=https://raw.githubusercontent.com/anthropics/rattle/$ref/x86-model/x86/lean
while read -r _ path; do
    case "$path" in
        X86/*) mkdir -p "$work/${path%/*}" ;;
        lean-toolchain|lake-manifest.json|lakefile.toml) ;;
        *) echo "Unexpected Rattle path $path" >&2; exit 1 ;;
    esac
    if [ -n "${RATTLE:-}" ]; then
        cp "$RATTLE/x86-model/x86/lean/$path" "$work/$path"
    else
        curl --fail --silent --show-error --location --retry 2 --max-time 60 \
            "$src/$path" -o "$work/$path"
    fi
done < "$probe/sources.sha256"
(
    cd "$work"
    shasum -a 256 -c "$probe/sources.sha256" >/dev/null
    lake build X86.Arith.Scalar
    lake env lean --run "$probe/Trace.lean" > expected
    test "$(wc -l < expected)" -eq 2744
    cut -d ' ' -f 1-3 expected > inputs
)

# Only relocation-free bytes cross the boundary from ELF into the host object.
"$keel" asm --target x86_64-unknown-linux-gnu "$probe/probe.s" -o "$work/probe.o"
root=
if command -v llvm-objcopy >/dev/null; then
    copy=llvm-objcopy
elif command -v objcopy >/dev/null; then
    copy=objcopy
else
    root=$(rustc --print sysroot)
    host=$(rustc -vV | awk '/^host:/ {print $2}')
    copy="$root/lib/rustlib/$host/bin/rust-objcopy"
fi
cd "$work"
if [ -n "$root" ]; then
    DYLD_LIBRARY_PATH="$root/lib" LD_LIBRARY_PATH="$root/lib" \
        "$copy" -O binary -j .text probe.o probe.bin
else
    "$copy" -O binary -j .text probe.o probe.bin
fi
shasum -a 256 probe.bin
"${CC:-cc}" "$@" -O2 -Wall -Wextra -Werror "$probe/entry.S" "$probe/observe.c" -o observe
./observe < inputs > actual
if ! cmp expected actual; then
    diff -u expected actual | head -30
    exit 1
fi
echo "Rattle $ref and Keel-assembled ADD, ADC and SBB agreed on all 2,744 traces."
