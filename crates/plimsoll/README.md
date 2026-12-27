# plimsoll

This library owns the device models and their observable state transitions. Keep it buildable
with the host toolchain alone. CPU adapters and driver probes consume the library separately.

Run `cargo test --locked -p plimsoll` from the workspace root. See the
[verification plan](../../docs/verification.md) for the evidence expected with each model.

## STM32H723 GPIO output

[`GpioOutput`](src/stm32h723/gpio.rs) models one clocked port outside reset. The caller maps
the port base. All offsets are relative and all transfers are little-endian. See
[RM0468 Rev 3 §11.3][gpio] and [§§11.4.6–7][registers].

| Offset | Register | Observable behavior |
|---|---|---|
| 0x14 | ODR | The 16 output bits reset to zero. A store replaces the addressed lanes. |
| 0x18 | BSRR | The low half sets bits and the high half resets them. Set wins on a conflict. Reads yield zero. |

The model accepts naturally aligned byte, halfword and word transfers. Reserved ODR bits
read as zero in this model. It rejects writes setting reserved bits and unsupported
transactions before changing state. This is a diagnostic choice. The CPU adapter owns any
instruction splitting and fault delivery. No behavior is claimed for pad voltage, routing,
IDR, clock transitions, interrupt latency or electrical contention. [ES0491 Rev 9][errata]
was checked for exceptions affecting these two registers.

The [register tests](tests/gpio.rs) enumerate the eight per-pin combinations of old state,
set and reset. They also exercise a mixed request across all 65,536 initial latch values.
The [Kani harness](../../proofs/gpio.rs) checks a full-width BSRR write with an arbitrary
initial latch, request word and selected pin. It also checks that BSRR reads back zero.
The proof covers this single transition. Subword writes have example coverage.

Run `just prove-gpio` at the workspace root with standalone Kani. The tested versions are
Kani 0.68.0 and CBMC 6.11.0. This path needs neither Keel nor vendor files.

[gpio]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=512
[registers]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=520
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
