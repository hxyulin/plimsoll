# plimsoll

This library owns the device models and their observable state transitions. Keep it buildable
with the host toolchain alone. CPU adapters and driver probes consume the library separately.

Run `cargo test --locked -p plimsoll` from the workspace root. See the
[verification plan](../../docs/verification.md) for the evidence expected with each model.
