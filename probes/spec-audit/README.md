# STM32H723 specification claim audit

Zero-dependency Rust checker for [docs/spec-claims.toml](../../docs/spec-claims.toml).

```sh
sh probes/spec-audit/run.sh
```

## Checks

1. Every `[[claim]]` has a unique ID, spec citation, valid status (`silicon-verified`, `proved`,
   `svd-audited`, `sim-only` or `assumption`), existing `crates/plimsoll/src/...` module and
   consistent evidence.
2. Every `proofs/<file>.rs::<harness>` reference resolves to an existing `#[kani::proof]`
   function in that file.
3. Every `proofs/*.rs` file in `proofs/` and every peripheral module under
   `crates/plimsoll/src/stm32h723/` is accounted for in `docs/spec-claims.toml`.
4. Every `probes/hw-diff::<suite>:<obs_id>` reference resolves to a `log.push(<obs_id>, ...)`
   inside that suite in `probes/hw-diff/guest/src/suites.rs`.
5. Every referenced probe directory, test file and document exists on disk.
6. Prints counts by verification status and enumerates every `sim-only` and `assumption` claim
   so unproved or unmeasured gaps remain visible.
