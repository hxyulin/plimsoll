# plimsoll

This library owns the device models and their observable state transitions. Keep it buildable
with the host toolchain alone. CPU adapters and driver probes consume the library separately.

Run `cargo test --locked -p plimsoll` from the workspace root. See the
[verification plan](../../docs/verification.md) for the evidence expected with each model.

## STM32H723 peripheral models

| Model | Scope |
|---|---|
| [Spi](../../docs/serial-buses.md#spi), [I2c](../../docs/serial-buses.md#i2c-v2), [OctoSpi](../../docs/serial-buses.md#octospi) | Serial buses with external peers |
| [UsbOtgHs](../../docs/usb.md) | Full-speed USB device transfers |
| [PwmTimer](../../docs/pwm-iwdg.md#pwm-timers) | TIM1, TIM3, TIM5 and TIM12 waveforms and events |
| [Iwdg](../../docs/pwm-iwdg.md#iwdg1) | IWDG1 reload windows and reset |
| [Rcc](../../docs/system-peripherals.md#rcc-and-pwr) | RCC and PWR clock selection, gating and reset |
| [Exti](../../docs/system-peripherals.md#exti-and-syscfg) | SYSCFG routing and GPIO edge interrupts |
| [Adc1](../../docs/system-peripherals.md#adc1) | Regular conversions from explicit samples |
| [RtcBackup](../../docs/system-peripherals.md#rtc-backup) | Protected backup words across system resets |
| [Stm32h723](../../docs/soc.md) | Unified SoC bus: GPIO A–H, DMA1/2, 8 UARTs, FDCAN1–3 shared RAM, MPU/SCB/RNG/CRS/DBGMCU/OCTOSPIM/FLASH |
| [Dcmi, Adc3, Wwdg1, CrcUnit, Bdma, RtcCalendar](../../docs/extra-peripherals.md) | Camera, 12-bit ADC3 internal channels, window watchdog, CRC, D3 BDMA and RTC calendar/tamper |

## STM32H723 interrupt delivery

[`Interrupts`](src/stm32h723/interrupts.rs) connects [SysTick](../../docs/systick.md) and
[DMA1](../../docs/dma.md) to the [NVIC](../../docs/nvic.md). It takes absolute
register addresses, explicit clocks and [USART3 and UART5 line events](../../docs/usart-rx.md).
Call `usart3_input` or `uart5_input` for each line observation, `advance_usart3_tx` for transmit time and
`grant_dma` for each bus grant.
The caller provides memory read and write callbacks. Clock and memory effects stay
independent of CPU instruction count.

VTOR at 0xE000ED08 starts at zero and takes aligned 32-bit accesses. The highest external
position, 162, needs 179 vector slots including system exceptions. The next power of two
is 256 words. The model rejects table bases that are not 1 KiB aligned. See
[PM0253 Rev 6 §§2.4.4 and 4.3.4][vectors] and [RM0468 Rev 3 Table 140][irqs].

Call `select(primask)` to get the exception and its vector word address. Fetch the handler
and stack the interrupted CPU context. Call `accept` only after both succeed and before any
new stimulus. On successful exception return call `complete` before selecting again. The
model samples the DMA and USART interrupt lines after device events and register accesses. It keeps
COUNTFLAG independent of SysTick pending state.

The [host tests](tests/interrupts.rs) check the connection without a CPU. The
[CMSIS guest](../../probes/interrupts/README.md) uses Keel to fetch vectors and execute
nested handlers. Neither path models exception latency, the cache or fault escalation.

[vectors]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf#page=42
[irqs]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=732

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

## STM32H723 GPIOD startup

[`Gpiod`](src/stm32h723/gpiod.rs) adds clock gating, reset and pin configuration to
`GpioOutput`. All addresses are absolute ([RM0468 Rev 3 Table 7][map]). Both RCC bits
start clear. Use aligned words for RCC and naturally aligned byte, halfword or word
transactions for GPIOD.

| Address | Register | Behavior |
|---|---|---|
| 0x580244E0 or 0x58024540 | AHB4ENR or C1_AHB4ENR | Bit 3 enables the same gate through either address. |
| 0x58024488 | AHB4RSTR | Bit 3 asserts reset. Clearing it releases reset. |
| 0x58020C00 | MODER | All 16 pins reset to analog mode (0xFFFFFFFF). |
| 0x58020C04 | OTYPER | Bits 0–15 select open drain when set. |
| 0x58020C08, 0x58020C0C | OSPEEDR, PUPDR | Store speed and pull fields. Reject pull encoding 3. |
| 0x58020C14, 0x58020C18 | ODR, BSRR | Use the latch semantics above. |
| 0x58020C20, 0x58020C24 | AFRL, AFRH | Store four bits per alternate function selector. |

The gate follows one timing scenario from [§8.5.10][gate]. D3 starts in DRun. After a
rising GPIODEN bit, supply two AHB4 periods with `advance_ahb_clocks(2)` before using
the port. This selects the maximum enable delay. Register accesses consume no implicit
time. Disable stops the clock immediately and retains the port state. The model excludes
races with a trailing edge during the possible 1.5-period disable delay. Without an active
clock, writes are ignored and reads return `RegisterError::State` to flag invalid data.
This diagnostic makes no prediction of a bus fault.

Asserting GPIODRST resets MODER to analog, clears the other port registers and leaves
GPIODEN alone. The model rejects port accesses during reset, other RCC bits, reserved
settings and unsupported registers including IDR and LCKR. See [§8.7.30][reset],
[§8.7.42 Table 65][enable] and [§§11.4.1–4, 6–7, 9–10][config].

`drive(pin)` reports the output buffer state from [§§11.3.9–10, 12–13][drive].
Input and analog modes release the buffer. Open drain drives low or releases the buffer.
Push-pull drives the latched level. Alternate mode returns a diagnostic because the
peripheral signal is external to this model. Pin routing, pad voltage, pull strength,
slew rate, domain wakeup and reset pulse timing are outside scope. [ES0491 Rev 9][errata]
lists no exception for these operations on revisions A and Z.

The [tests](tests/gpiod.rs) cover both gate addresses, all 16 pins, reset, subword
updates and rejected transfers. Run `just prove-gpiod` to check the [Kani harness][proof].
It tries one preload at every 32-bit AHB4 period count after enable. It checks the latch,
drive and subsequent reset for every 16-bit preload, output type word and selected pin.
The [ST startup probe][startup] separately exercises the compiled HAL.

[map]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=134
[gate]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=353
[reset]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=414
[enable]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=438
[config]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=518
[drive]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=514
[proof]: ../../proofs/gpiod.rs
[startup]: ../../probes/st-gpio-startup/README.md

## Clocked peripherals

TIM2, USART and FdcanRecovery accept aligned words at peripheral-relative byte offsets.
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

### STM32H723 FDCAN1 messages

[Fdcan1](../../docs/fdcan.md) uses absolute addresses for registers and message RAM.
It connects both interrupt lines and supports standard classic and FD data frames.
The [Embassy replay](../../probes/embassy-can/README.md) exercises both buffered drivers.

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
