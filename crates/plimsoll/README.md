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

## Clocked peripherals

TIM2, USART and FDCAN accept aligned 32-bit transfers at peripheral-relative byte offsets.
Unsupported registers, configurations and state transitions return `RegisterError` before
changing state. These diagnostics describe the model's limits. The caller supplies time and
external events. No pin route, clock tree, CPU fault or interrupt latency is assumed.

### STM32H723 TIM2

[`Tim2`](src/stm32h723/tim2.rs) counts kernel clocks supplied to `advance_clocks` before
the prescaler. It implements continuous edge-aligned up-counting, four frozen output
compare channels, update events, prescaler and reload preloads, and interrupt status.
See [RM0468 Rev 3 §§44.3.1–2][timer] and [§§44.4.1, 4–6, 12–19][timer-reg].

The [tests](tests/tim2.rs) compare batches against a single-edge counter for ARR from 0
through 10, divisors from 1 through 5 and CCR1 from 0 through ARR + 1. They also check
32-bit wrap, buffered changes across periods, software updates, masked flags and clearing
flags by writing zero. The model requires CNT at or below the active ARR. Set CCR values
only while stopped at zero to exclude the consecutive-match case in [ES0491 Rev 9
§2.14.2][errata]. External triggers, output waveforms and DMA are outside scope.

Run `just prove-tim2` to check [one unprescaled edge](../../proofs/tim2.rs) at every
valid 32-bit counter, reload and channel 1 compare value. The proof checks CNT, UIF and
CC1IF with and without update suppression. It starts with clear flags and a static reload.

### STM32H723 USART driver enable

[`UsartTx`](src/stm32h723/usart.rs) starts after transmitter startup. Each call to
`advance_samples` supplies time in eighths or sixteenths of a bit according to OVER8.
It exposes digital TX and DE levels for non-FIFO 8N1, with one active character and one
queued. A continuous burst pays the DEAT and DEDT delays once. A TDR write during DEDT
waits for the remaining delay and another DEAT. See [RM0468 Rev 3 §53.5.20][rs485] and
[§§53.8.1, 4, 13][usart-reg].

The [tests](tests/usart.rs) check each sample of a 0xff frame for all 1,024 guard pairs at
both oversampling rates. They also check an active-low burst with DEAT = 3 and DEDT = 7.
The model excludes baud generation, startup, status flags including TC, receive, DMA and
the synchronous modes affected by [ES0491 Rev 9 §2.19][errata].

Run `just prove-usart` to check the [Kani harness](../../proofs/usart.rs). It compares
the TX and DE levels against an independent 8N1 bit pattern at any 32-bit sample offset.
It covers all byte values, guard settings, oversampling rates and DE polarities for one
frame or two frames queued at the start. Writes during DEDT remain a separate host test.

### STM32H723 FDCAN recovery

[`FdcanRecovery`](src/stm32h723/fdcan.rs) consumes sampled nominal bus levels through
`observe_bits`. It uses CCCR.INIT and CCE to protect NBTP. `nominal_bit_clocks` gives
the programmed number of input clocks per bit before resynchronization. The supported
range is 4 to 81 time quanta with SJW at most TSEG2. See [RM0468 Rev 3 §61.4.1][can]
and [§§61.5.6–7, 13, 15][can-reg].

Initial integration requires 11 consecutive recessive samples. `inject_bus_off` supplies
a burst of nominal bit-zero transmit errors that takes an idle controller to bus-off.
Software must clear INIT to begin recovery. Each group of 11 recessive samples sets LEC
to Bit0Error. Reading PSR resets LEC to NoChange. Writing one clears the corresponding
IR flag. After 129 complete groups, BO clears and ACT reports idle. The model holds the
transmit gate for one further nominal bit per [Bosch M_CAN AN004 v1.0 §2][bosch].
An open gate alone cannot guarantee a free bus.

The [tests](tests/fdcan.rs) interrupt recovery at all 1,419 partial positions. The
[Kani harness](../../proofs/fdcan.rs) checks BO, ACT and the transmit gate after an
arbitrary partial prefix, a dominant gap and a final recessive run. Each of the last two
lengths ranges over all 32-bit unsigned counts. This is a single-interruption property.
Run `just prove-fdcan` at the workspace root with standalone Kani.

The model rejects restarting INIT during recovery. It excludes message RAM, arbitration,
individual errors, counter readback, clock-domain delays and the CAN FD data phase.
The affected configurations in [ES0491 Rev 9 §2.22][errata] are outside scope.

[timer]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1663
[timer-reg]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1706
[rs485]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2099
[usart-reg]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2107
[can]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2507
[can-reg]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2571
[bosch]:
  https://www.bosch-semiconductors.com/media/ip_modules/pdf_2/m_can/m_can_an004_v1-0_busoff_recovery_handling.pdf#page=7
