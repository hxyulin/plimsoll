# Comparing x86 arithmetic with Rattle

This optional probe uses [Rattle's scalar instruction definitions][scalar] as an independent
reference for three arithmetic operations in a sequence assembled by Keel. It runs separately
from the STM32 workspace. It requires no firmware, Linux VM or AnTT installation.

## Running the comparison

Build Keel's release CLI in its own checkout with `cargo build --release -p keel --bin keel`.
Then run this command at the Plimsoll root.

```sh
KEEL=/path/to/keel sh probes/rattle-x86/run.sh
```

The host needs x86-64 Linux or macOS with x86-64 execution support, a C compiler, Lean 4.33.1
with Lake, `shasum`, and `llvm-objcopy`, GNU `objcopy` or the Rust toolchain's
`rust-objcopy`. On Apple Silicon the program runs through Rosetta. Report that result as
a comparison with Rosetta. Native x86 hardware needs its own run.

The [runner](run.sh) uses curl to download the 28 Lean modules and three project files
in [sources.sha256](sources.sha256) at Rattle revision
[`3237c1496bb7566637d2bacf51c67d8c984d4e56`][source]. It checks all digests before running
Lake in a temporary directory. For offline use with that Lean toolchain installed, set
`RATTLE` to a local Rattle repository root. The same digests apply. Only the
`X86.Arith.Scalar` dependency tree builds. The runner reports the Keel code's SHA-256 digest.

## What the comparison covers

[Trace.lean](Trace.lean) uses 14 boundary values for each of two registers and an isolated
64-bit memory cell. It predicts all 2,744 traces using Rattle's arithmetic and flag helpers.
[probe.s](probe.s) runs the corresponding sequence. Keel assembles relocation-free ELF
instructions. The [host entry](entry.S) includes their exact bytes in the native object.
Only the three input words pass into the [observation program](observe.c).

| Instruction | Effect checked |
|---|---|
| `add rax, rsi` | Sum in RAX and the carry used by ADC |
| `adc qword ptr [rdx + 8], rdi` | Updated cell and the carry used by SBB |
| `sbb eax, esi` | Difference with borrow and zero-extension into RAX |

Each operation also checks CF, PF, AF, ZF, SF and OF. The comparison excludes other RFLAGS
bits. Mismatch rows contain unsigned decimal words in this order.

```text
a b initial_cell sum flags_after_add final_cell flags_after_adc final_rax flags_after_sbb
```

The test supplies operand routing, register widths and a single memory cell without
concurrent writers. It calls the same scalar helpers as [Rattle's arithmetic dispatch][dispatch].
It does not exercise Rattle's decoder, instruction dispatch, memory ordering, faults or system
calls. It does not establish that a future Rust port preserves Rattle's semantics or proofs.

For full guest execution, [Rattle's Linux runner][runner] requires an x86-64 Linux host.
A follow-up comparison could link the same assembly into a Linux executable and compare its
trace under that runner with native execution. Keep that separate from the scalar check.

[source]: https://github.com/anthropics/rattle/tree/3237c1496bb7566637d2bacf51c67d8c984d4e56/x86-model
[scalar]:
  https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/x86-model/x86/lean/X86/Arith/Scalar.lean
[dispatch]:
  https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/x86-model/x86/lean/X86/Insn/General/Arithmetic.lean#L52-L61
[runner]:
  https://github.com/anthropics/rattle/blob/3237c1496bb7566637d2bacf51c67d8c984d4e56/x86-model/x86-run/README.md
