# Plimsoll

Plimsoll is a Rust workspace for testing firmware drivers against independently specified device
models. The first target is the STM32H723. The name comes from the load line on a ship.

The [device library][devices] models GPIOD clock gating, reset and pin configuration, GPIO output,
TIM2 counting, USART driver-enable timing, FDCAN transfers and recovery, interrupt arbitration,
SysTick and full-duplex USART3 FIFOs with receive and transmit DMA. It has no external dependencies.
Each model covers a documented subset of the peripheral. CPU execution, proofs and driver
comparisons are optional.

## STM32H723 peripheral models

| Model | Scope |
|---|---|
| [Spi](docs/serial-buses.md#spi), [I2c](docs/serial-buses.md#i2c-v2), [OctoSpi](docs/serial-buses.md#octospi) | Serial buses with external peers |
| [UsbOtgHs](docs/usb.md) | Full-speed USB device transfers |
| [PwmTimer](docs/pwm-iwdg.md#pwm-timers) | TIM1, TIM3, TIM5 and TIM12 waveforms and events |
| [Iwdg](docs/pwm-iwdg.md#iwdg1) | IWDG1 reload windows and reset |
| [Rcc](docs/system-peripherals.md#rcc-and-pwr) | RCC and PWR clock selection, gating and reset |
| [Exti](docs/system-peripherals.md#exti-and-syscfg) | SYSCFG routing and GPIO edge interrupts |
| [Adc1](docs/system-peripherals.md#adc1) | Regular conversions from explicit samples |
| [RtcBackup](docs/system-peripherals.md#rtc-backup) | Protected backup words across system resets |
| [Stm32h723](docs/soc.md) | Unified SoC bus: GPIO A–H, DMA1/2, 8 UARTs, FDCAN1–3 shared RAM, MPU/SCB/RNG/CRS/DBGMCU/OCTOSPIM/FLASH |
| [Dcmi, Adc3, Wwdg1, CrcUnit, Bdma, RtcCalendar](docs/extra-peripherals.md) | Camera, 12-bit ADC3 internal channels, window watchdog, CRC, D3 BDMA and RTC calendar/tamper |

## Local checks

With Rust available through rustup, run these commands from the repository root.

```sh
cargo test --locked --workspace
sh ci/check.sh
```

The check script runs formatting, Clippy, tests, a release build, documentation and a dependency
report. The host build needs no board, vendor SDK, firmware repository or CPU interpreter.
The repository pins the compiler and commits the lockfile.

If you use Just, run `just test`, `just fmt` or `just ci`. Optional repository checks run with
`prek run --all-files`.

## Verification checks

| Command | Scope |
|---|---|
| `just test` | Peripheral register and interrupt integration tests |
| `KEEL=/path/to/keel just interrupts` | [CMSIS guest](probes/interrupts/README.md) with relocated vectors, nested handlers and DMA fault recovery |
| `just prove-nvic` | [NVIC](docs/nvic.md) preemption and return for DMA and SysTick under all priority groupings |
| `just prove-systick` | [SysTick](docs/systick.md) counter transition and reload period across the 24-bit range |
| `just prove-usart-rx` | [USART3](docs/usart-rx.md) FIFO order, overrun, DMA cancellation and concurrent transmission |
| `KEEL=/path/to/keel just embassy-can` | [Embassy CAN replay](probes/embassy-can/README.md) with FIFO retries, recovery, FD and a missed setup notification |
| `KEEL=/path/to/keel just embassy-peripherals` | [Embassy peripheral replay](probes/embassy-peripherals/README.md) for SPI, I2C, ADC1, PWM, EXTI, USB and IWDG with fault injection |
| `just svd-audit` | [SVD/metapac audit](probes/svd-audit/README.md) of 52 peripheral bases, 728 offsets, 576 RCC bits, NVIC IRQs and DMAMUX routes |
| `KEEL=/path/to/keel just hw-conformance` | [Hardware differential probe](probes/hw-conformance/README.md) with 240 bare-metal observations ready to flash and `--diff` on silicon |
| `KEEL=/path/to/keel just embassy-usart` | [Embassy USART replay](probes/embassy-usart/README.md) including full duplex, cancellation, missed wakeups and DMA errors |
| `just prove-dma` | [DMA1](docs/dma.md) receive blocks, bus errors and stream isolation |
| `cargo test --locked --test gpio` | Register behavior, byte lanes, conflict priority and rejected accesses |
| `just prove-gpio` | All initial latch values, all 32-bit set/reset words and every pin, using standalone Kani |
| `just prove-gpiod` | Clock delay, preload, output type and reset for every GPIOD pin |
| `KEEL=/path/to/keel just hal-gpio-startup` | [ST HAL startup](probes/st-gpio-startup/README.md) from a gated clock through reset and pin configuration |
| `KEEL=/path/to/keel just hal-gpio` | The STM32CubeH7 GPIO driver at two optimization levels, starting from every latch value |
| `KEEL=/path/to/keel just embassy-gpio` | Embassy Flex operations starting from every latch value |
| `FLUX=/path/to/flux-lang KEEL=/path/to/keel just flux-thumb` | Compare one fixed-width Rust function with rustc and Flux plus Keel |
| `FLUX=/path/to/flux-lang KEEL=/path/to/keel just flux-gpio-startup` | [Rust startup](probes/flux-gpio-startup/README.md) with Flux and rustc on the same GPIOD model |
| `just prove-tim2` | One unprescaled counter step, overflow and channel 1 compare across the full register range |
| `just prove-usart` | Every TX and DE sample for a single byte or two contiguous bytes |
| `just prove-fdcan` | [FDCAN1](docs/fdcan.md) interrupted recovery and FIFO request preservation across INIT |
| `just prove-rcc` | [RCC](docs/system-peripherals.md#rcc-and-pwr) PLL locks, Table 16 flash wait states and manual readiness |
| `just prove-exti` | [EXTI](docs/system-peripherals.md#exti-and-syscfg) Table 144 masked-edge non-latching and IRQ routing |
| `just prove-iwdg` | [IWDG1](docs/pwm-iwdg.md#iwdg1) exact LSI countdown and window-mode reset boundaries |
| `just prove-rtc-backup` | [RTC backup](docs/system-peripherals.md#rtc-backup) DBP write gating and reset retention across all 32 words |
| `just prove-pwm-timer` | [PWM timers](docs/pwm-iwdg.md#pwm-timers) TIM1 MOE output gating, UG preload and single-edge updates |
| `just prove-adc` | [ADC1](docs/system-peripherals.md#adc1) PCSEL preselection, resolution extraction and atomic busy writes |
| `just prove-spi` | [SPI](docs/serial-buses.md#spi) MODF teardown and simplex TX-only transfers |
| `just prove-i2c` | [I2C](docs/serial-buses.md#i2c-v2) BUSY/ARLO, BERR, clock stretching and atomic CR2 rejection |
| `just prove-mpu-cache` | [MPU and SCB](docs/soc.md#startup-and-core-registers) subregion priority and DMA/D-cache coherency hazards |
| `just prove-usb-flush` | [USB OTG_HS](docs/usb.md) active-IN TXFFLSH protection and multi-packet bounds |
| `just prove-wwdg` | [WWDG1](docs/extra-peripherals.md) exact timeout and early-refresh window reset boundaries |
| `just prove-crc` | [CRC](docs/extra-peripherals.md) bitwise agreement across polynomial widths and reversal modes |
| `KEEL=/path/to/keel just rattle-x86` | Compare ADD, ADC and SBB effects against Rattle's scalar operations |

The [ST HAL probe](probes/st-gpio/README.md) and [interrupt replay](probes/interrupts/README.md)
use Arm GNU GCC. The interrupt replay requires [Keel with SysTick and PendSV][interrupt-keel].
The [Embassy GPIO](probes/embassy-gpio/README.md) and [USART](probes/embassy-usart/README.md)
probes use stock Rust. The USART replay also needs Thumb MOV to PC. These probes need a local
[Keel](https://github.com/hxyulin/keel) checkout. The [compiler comparison][compiler] also
needs a compatible Flux checkout. The [Rattle comparison](probes/rattle-x86/README.md) uses
Lean and a Keel release binary. The default CI job only needs the host Rust toolchain.

The original probes used [Keel at `810ca78e6`][tested]. The GPIOD startup, ST output,
Embassy output and Flux comparisons also passed with
[Keel at `a58930cf9`](https://github.com/hxyulin/keel/commit/a58930cf91c02ed5762db50ade8cfb28018b474f).

[compiler]: probes/flux-thumb/README.md
[interrupt-keel]: https://github.com/hxyulin/keel/commit/0e74c156417248b8b985308ae88ecfbedaf295c3
[tested]: https://github.com/hxyulin/keel/commit/810ca78e6911ea9c40bd75fcca0e38728866d376

[devices]: crates/plimsoll/README.md

## Driver bugs reproduced

The [Embassy USART replay](probes/embassy-usart/README.md) reproduces each of these with
unmodified embassy-stm32 0.6.0 in simulation. None has been confirmed on a board.

| Behavior in embassy-stm32 0.6.0 | Upstream |
|---|---|
| A pending DMA read polled before `flush()` clears TC and the flush never completes | Fixed by [#7412](https://github.com/embassy-rs/embassy/pull/7412) |
| A framing error while `read_until_idle` starts leaves the read pending | Reproduced at [`81c866f`][embassy-main] |
| An idle gap while `read_until_idle` starts is lost and two messages merge | Reproduced at [`81c866f`][embassy-main] |
| A read after `Overrun` returns bytes from the old packet | Later versions not tested |
| A failed DMA memory write panics in the interrupt handler | Same code at [`81c866f`][embassy-main] |
| Status bits are copied into reserved interrupt-clear bits | Same code at [`81c866f`][embassy-main] |

[embassy-main]: https://github.com/embassy-rs/embassy/commit/81c866f661da0733c8bd2dcdc169420f9256dc60

## How it fits together

A register test supplies a documented sequence of reads, writes and external events.
A CPU adapter can supply the same operations from a compiled guest. Both paths use the
same device implementation. The expected observations come from the device specification.

Start with the [device library](crates/plimsoll). The [verification plan](docs/verification.md)
describes how to add a model, compare drivers and distinguish a simulated result from a
hardware measurement.
