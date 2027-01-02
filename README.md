<h1 align="center">Plimsoll</h1>
<p align="center">Deterministic STM32H723 peripheral and SoC models for testing firmware drivers.</p>
<p align="center">
  <a href="https://github.com/hxyulin/plimsoll/actions/workflows/ci.yml"><img alt="CI status" src="https://github.com/hxyulin/plimsoll/actions/workflows/ci.yml/badge.svg?branch=main"></a>
  <a href="Cargo.toml"><img alt="Rust 1.100.1 or newer" src="https://img.shields.io/badge/rustc-1.100.1%2B-dea584?logo=rust"></a>
  <a href="crates/plimsoll/Cargo.toml"><img alt="Zero dependencies" src="https://img.shields.io/badge/dependencies-0-brightgreen"></a>
  <a href="Cargo.toml"><img alt="Forbid unsafe code" src="https://img.shields.io/badge/unsafe-forbidden-brightgreen"></a>
  <a href="proofs"><img alt="31 Kani proof suites" src="https://img.shields.io/badge/Kani_proofs-31_suites-blue"></a>
</p>
<p align="center">
  <a href="crates/plimsoll/README.md">Device Library</a> ·
  <a href="docs/soc.md">SoC Model</a> ·
  <a href="docs/verification.md">Verification Plan</a> ·
  <a href="probes">Driver Probes</a> ·
  <a href="proofs">Kani Proofs</a>
</p>

Plimsoll is a Rust workspace for verifying embedded drivers against independently specified
device models. The first target is the STM32H723. The name comes from the load line on a ship.

Each model in the [device library](crates/plimsoll/README.md) consumes explicit bus
transactions, clocks and external events, and rejects unmodeled registers or states atomically
before mutating state. The library has zero external dependencies and forbids `unsafe` code.
CPU execution, Kani proofs, SVD audits and compiled driver replays are optional.

```rust
use plimsoll::stm32h723::{RegisterError, Stm32h723};

const RCC_AHB4ENR: u32 = 0x5802_44e0;
const GPIOD_MODER: u32 = 0x5802_0c00;
const GPIOD_ODR: u32 = 0x5802_0c14;
const GPIOD_BSRR: u32 = 0x5802_0c18;

fn main() -> Result<(), RegisterError> {
    let mut soc = Stm32h723::default();

    // Accessing GPIOD before RCC enables its clock fails without mutating state.
    assert_eq!(soc.write32(GPIOD_MODER, 0xffff_fffd), Err(RegisterError::State));

    // Enable GPIOD (AHB4ENR bit 3), set PD0 to push-pull output, and drive it high.
    soc.write32(RCC_AHB4ENR, 1 << 3)?;
    soc.write32(GPIOD_MODER, 0xffff_fffd)?;
    soc.write32(GPIOD_BSRR, 1 << 0)?;
    assert_eq!(soc.read32(GPIOD_ODR)?, 1 << 0);
    Ok(())
}
```

## What Plimsoll models

Each peripheral covers a documented subset of ST's STM32H723 manuals (RM0468 Rev 3, DS13313
Rev 5, ES0491 Rev 9 and PM0253 Rev 6).

| Area | Models and scope |
| --- | --- |
| Unified SoC | [`Stm32h723`](docs/soc.md): GPIO A–H, DMA1/2 + DMAMUX1 (8/16/32-bit, FIFO, DBM, M2M), 8 UARTs, FDCAN1–3 shared message RAM + [`CanBus`](docs/soc.md#can), RCC/PWR, SYSCFG/EXTI, CRC, MPU/SCB/FLASH/RNG/CRS/DBGMCU/OCTOSPIM |
| Core, cache and interrupts | [`Nvic`](docs/nvic.md) (`PRIMASK`/`FAULTMASK`/`BASEPRI`, `SHPR1–3`, tail-chaining), [`SysTick`](docs/systick.md), [`Interrupts`](crates/plimsoll/README.md#stm32h723-interrupt-delivery), [`Mpu`](docs/soc.md#startup-and-core-registers) and [`DataCache`](docs/dcache.md) (32 KiB 4-way L1 D-cache with all six maintenance ops) |
| Clocks, power and GPIO | [`Rcc`](docs/system-peripherals.md#rcc-and-pwr) PLL bounds, RM0468 Table 16 flash wait states and manual readiness; [`Exti`](docs/system-peripherals.md#exti-and-syscfg); [`GpioOutput` and `Gpiod`](crates/plimsoll/README.md#stm32h723-gpio-output); [`RtcBackup`](docs/system-peripherals.md#rtc-backup) |
| Serial buses | [`Spi`](docs/serial-buses.md#spi) (simplex TX-only, `MODF`), [`I2c`](docs/serial-buses.md#i2c-v2) (`BERR`/`ARLO`, clock stretching, IRQ 31/32 split), [`OctoSpi`](docs/serial-buses.md#octospi), [`UsartTx`](crates/plimsoll/README.md#stm32h723-usart-driver-enable) (RS-485 DE timing), [`USART3`/`UART5`](docs/usart-rx.md) FIFOs with [`Dma1`](docs/dma.md) |
| CAN and USB | [`Fdcan1`](docs/fdcan.md) and [`FdcanRecovery`](crates/plimsoll/README.md#stm32h723-fdcan-recovery) (classic/FD frames, TX ACK errors, BRS timestamps, bus-off); [`UsbOtgHs`](docs/usb.md) (FS device transfers, active-IN `TXFFLSH` protection) |
| Timers and watchdogs | [`Tim2`](crates/plimsoll/README.md#stm32h723-tim2), [`PwmTimer`](docs/pwm-iwdg.md#pwm-timers) (TIM1, TIM3, TIM5 and TIM12 waveforms, MOE, preload and DMA), [`Iwdg`](docs/pwm-iwdg.md#iwdg1) and [`Wwdg1`](docs/extra-peripherals.md#wwdg1) |
| Analog, camera and D3 | [`Adc1`](docs/system-peripherals.md#adc1), [`Adc3`](docs/extra-peripherals.md#adc3) (12-bit internal channels), [`Dcmi`](docs/extra-peripherals.md#dcmi), [`CrcUnit`](docs/extra-peripherals.md#crc), [`Bdma`](docs/extra-peripherals.md#bdma-and-dmamux2) and [`RtcCalendar`](docs/extra-peripherals.md#rtc-and-tamper) |

## Getting started

Plimsoll pins Rust `1.100.1` in [rust-toolchain.toml](rust-toolchain.toml) and commits
[Cargo.lock](Cargo.lock). The host workspace needs no board, vendor SDK, firmware repository or
CPU interpreter.

```sh
cargo test --locked --workspace
sh ci/check.sh
```

`ci/check.sh` runs formatting, Clippy with warnings denied, all workspace tests, a release build
with overflow checks enabled, rustdoc with warnings denied and a dependency check. With
[Just](https://github.com/casey/just), run `just test`, `just fmt` or `just ci`. Optional
repository hooks run with `prek run --all-files`.

## Verification

### Host and specification checks

| Command | Scope |
| --- | --- |
| `just test` | All peripheral register, SoC and interrupt integration tests |
| `cargo test --locked --test gpio` | GPIO byte lanes, conflict priority and rejected accesses |
| `just svd-audit` | [SVD and metapac audit](probes/svd-audit/README.md) of 52 peripheral bases, 765 register offsets, 576 RCC bits, NVIC vectors and DMAMUX routes |
| `just spec-audit` | [Specification claim matrix](docs/spec-claims.toml) cross-checking 51 claims against all 31 proof suites, 88 Kani harnesses, 34 peripheral modules and 78 silicon differential observations |

### Formal proofs (Kani)

Thirty-one standalone proof files (88 harnesses) check peripheral invariants over symbolic
domains without building a guest image.

| Command | Property checked |
| --- | --- |
| `just prove-gpio` | All initial latch values, all 32-bit BSRR words and every pin |
| `just prove-gpiod` | Clock delay, preload, output type and reset for every GPIOD pin |
| `just prove-nvic` | [NVIC](docs/nvic.md) preemption and return for DMA and SysTick across priority groupings |
| `just prove-systick` | [SysTick](docs/systick.md) counter transition and reload period across the 24-bit range |
| `just prove-dma` | [DMA1](docs/dma.md) receive blocks, bus errors and stream isolation |
| `just prove-tim2` | One unprescaled TIM2 step, overflow and channel 1 compare across the full 32-bit range |
| `just prove-usart` | Every TX and DE sample for one or two contiguous 8N1 bytes |
| `just prove-usart-rx` | [USART3](docs/usart-rx.md) FIFO order, overrun, DMA cancellation and concurrent transmission |
| `just prove-fdcan` | [FDCAN1](docs/fdcan.md) interrupted recovery and FIFO request preservation across INIT |
| `just prove-rcc` | [RCC](docs/system-peripherals.md#rcc-and-pwr) PLL locks, Table 16 flash wait states and manual readiness |
| `just prove-exti` | [EXTI](docs/system-peripherals.md#exti-and-syscfg) Table 144 masked-edge non-latching and IRQ routing |
| `just prove-iwdg` | [IWDG1](docs/pwm-iwdg.md#iwdg1) exact LSI countdown and window-mode reset boundaries |
| `just prove-rtc-backup` | [RTC backup](docs/system-peripherals.md#rtc-backup) DBP write gating and reset retention across all 32 words |
| `just prove-pwm-timer` | [PWM timers](docs/pwm-iwdg.md#pwm-timers) TIM1 MOE output gating, UG preload and single-edge updates |
| `just prove-adc` | [ADC1](docs/system-peripherals.md#adc1) PCSEL preselection, resolution extraction and atomic busy writes |
| `just prove-spi` | [SPI](docs/serial-buses.md#spi) `MODF` teardown and simplex TX-only transfers |
| `just prove-i2c` | [I2C](docs/serial-buses.md#i2c-v2) `BUSY`/`ARLO`, `BERR`, clock stretching and atomic `CR2` rejection |
| `just prove-mpu-cache` | [MPU and SCB](docs/soc.md#startup-and-core-registers) subregion priority and DMA/D-cache coherency hazards |
| `just prove-usb-flush` | [USB OTG_HS](docs/usb.md) active-IN `TXFFLSH` protection and multi-packet bounds |
| `just prove-wwdg` | [WWDG1](docs/extra-peripherals.md#wwdg1) exact timeout and early-refresh window reset boundaries |
| `just prove-crc` | [CRC](docs/extra-peripherals.md#crc) bitwise agreement across polynomial widths and reversal modes |
| `just prove-dcache` | [L1 D-cache](docs/dcache.md) set/way decoding, dirty writeback before refill and maintenance isolation |
| `just prove-dma-general` | [DMA1/DMA2](docs/soc.md#dma) double-buffer alternation, active-target protection and FIFO byte conservation |
| `just prove-can-extended` | [FDCAN](docs/soc.md#can) 11/29-bit arbitration total order and Error-Passive missing-ACK TEC ceiling |
| `just prove-nvic-basepri` | [NVIC](docs/nvic.md) `BASEPRI`/`FAULTMASK`/`PRIMASK`, `PRIGROUP` nesting, atomic tail-chaining and `ICSR` invariants |
| `just prove-octospi` | [OCTOSPI](docs/serial-buses.md#octospi) busy lock, indirect/memory-mapped transitions and FIFO byte conservation |
| `just prove-adc3` | [ADC3](docs/extra-peripherals.md#adc3) calibration, resolution masking, analog watchdog and internal channels |
| `just prove-bdma` | [BDMA](docs/extra-peripherals.md#bdma-and-dmamux2) SRAM4 bounds, circular reload, width packing and `TEIF` halting |
| `just prove-dcmi` | [DCMI](docs/extra-peripherals.md#dcmi) capture lock, cropping, byte-order packing and overrun isolation |
| `just prove-rtc-calendar` | [RTC calendar](docs/extra-peripherals.md#rtc-and-tamper) `WPR` unlock/relock, BCD fields and tamper backup wipe |
| `just prove-soc-bus` | [SoC bus](docs/soc.md) clock-gating atomicity and AHB4/APB1L peripheral reset isolation |

### Driver, compiler and hardware probes

These optional probes execute compiled ARM guests on a local [Keel](https://github.com/hxyulin/keel)
checkout and check silicon, HAL or compiler agreement.

| Command | Scope |
| --- | --- |
| `KEEL=/path/to/keel just hw-conformance` | [Hardware differential probe](probes/hw-conformance/README.md): 244 bare-metal observations verified bit-for-bit (244/244) on STM32H723VG Rev Z silicon |
| `cd probes/hw-diff/host && cargo run --release -- all --ssh <host>` | [Full silicon differential suite & ISA fuzzer](probes/hw-diff/README.md): 256 deep peripheral & ES0491 errata observations across 11 suites + 229,376 randomized 13-category Cortex-M7 snippets verified bit-for-bit on STM32H723VG Rev Z (~27–41k cases/s via persistent Verlet MEM-AP bridge + 400 MHz turbo stream) |
| `KEEL=/path/to/keel just embassy-peripherals` | [Embassy peripheral replay](probes/embassy-peripherals/README.md) for SPI, I2C, ADC1, PWM, EXTI, USB and IWDG with fault injection |
| `KEEL=/path/to/keel just embassy-usart` | [Embassy USART replay](probes/embassy-usart/README.md) with full duplex, cancellation, missed wakeups and DMA errors |
| `KEEL=/path/to/keel just embassy-can` | [Embassy CAN replay](probes/embassy-can/README.md) with FIFO retries, recovery, FD and a missed setup notification |
| `KEEL=/path/to/keel just embassy-gpio` | [Embassy Flex](probes/embassy-gpio/README.md) operations starting from every initial latch value |
| `KEEL=/path/to/keel just hal-gpio` | [STM32CubeH7 GPIO](probes/st-gpio/README.md) at two optimization levels from every initial latch value |
| `KEEL=/path/to/keel just hal-gpio-startup` | [ST HAL startup](probes/st-gpio-startup/README.md) from a gated clock through reset and pin configuration |
| `KEEL=/path/to/keel just interrupts` | [CMSIS guest](probes/interrupts/README.md) with relocated vectors, nested handlers and DMA fault recovery |
| `FLUX=/path/to/flux-lang KEEL=/path/to/keel just flux-thumb` | [Compiler comparison](probes/flux-thumb/README.md) of one fixed-width Rust function with rustc and Flux |
| `FLUX=/path/to/flux-lang KEEL=/path/to/keel just flux-gpio-startup` | [Rust startup](probes/flux-gpio-startup/README.md) with Flux and rustc on the same GPIOD model |
| `KEEL=/path/to/keel just rattle-x86` | [x86 comparison](probes/rattle-x86/README.md) of `ADD`, `ADC` and `SBB` against Rattle's scalar definitions |

The [ST HAL](probes/st-gpio/README.md) and [interrupt](probes/interrupts/README.md) probes use
Arm GNU GCC. The interrupt replay requires [Keel with SysTick and PendSV][interrupt-keel]. The
Embassy probes use stock Rust, and the USART replay also needs Thumb `MOV` to `PC`. The
[Rattle comparison](probes/rattle-x86/README.md) uses Lean and a Keel release binary. The
default CI job only needs the host Rust toolchain.

The original probes used [Keel at `810ca78e6`][tested]. The GPIOD startup, ST output, Embassy
output and Flux comparisons also passed with
[Keel at `a58930cf9`](https://github.com/hxyulin/keel/commit/a58930cf91c02ed5762db50ade8cfb28018b474f).

[interrupt-keel]: https://github.com/hxyulin/keel/commit/0e74c156417248b8b985308ae88ecfbedaf295c3
[tested]: https://github.com/hxyulin/keel/commit/810ca78e6911ea9c40bd75fcca0e38728866d376

## Driver findings reproduced

The Embassy probes reproduce each behavior below with unmodified `embassy-stm32 0.6.0` and
`embassy-usb-synopsys-otg 0.3.3` in simulation. The `OTG_HS` `SET_INTERFACE` teardown and missing
`SD0PID` (`DATA0` toggle reset) behavior has also been confirmed on physical STM32H723VG Rev Z
silicon with macOS xHCI (`libusb 1.0.30`); see [silicon findings](docs/silicon-findings.md). The
remaining USART, SPI and I2C findings have not yet been tested on a board.

| Probe | Behavior reproduced | Upstream status |
| --- | --- | --- |
| [USART](probes/embassy-usart/README.md) | A pending DMA read polled before `flush()` clears `TC` and the flush never completes | Fixed by [#7412](https://github.com/embassy-rs/embassy/pull/7412) |
| [USART](probes/embassy-usart/README.md) | A framing error while `read_until_idle` starts leaves the read pending | Reproduced at [`81c866f`][embassy-main] |
| [USART](probes/embassy-usart/README.md) | An idle gap while `read_until_idle` starts is lost and two messages merge | Reproduced at [`81c866f`][embassy-main] |
| [USART](probes/embassy-usart/README.md) | A read after `Overrun` returns bytes from the old packet | Later versions not tested |
| [USART](probes/embassy-usart/README.md) | A failed DMA memory write panics in the interrupt handler | Same code at [`81c866f`][embassy-main] |
| [USART](probes/embassy-usart/README.md) | Status bits are copied into reserved interrupt-clear bits | Same code at [`81c866f`][embassy-main] |
| [Peripherals](probes/embassy-peripherals/README.md#spi1) | `Spi::new_blocking_txonly` keeps full duplex, latching `OVR` on long writes; init writes reserved `IFCR` bits | Reproduced at `0.6.0` |
| [Peripherals](probes/embassy-peripherals/README.md#i2c1) | Early `BERR`/`ARLO` emits a redundant `STOP` after `PE` reset; held `BUSY` or SCL stretch polls indefinitely without `time` | Reproduced at `0.6.0` |
| [Peripherals](probes/embassy-peripherals/README.md#otg_hs-with-the-internal-full-speed-phy) | Repeated IN enable flushes an active FIFO (`EPENA=1`); disable skips `INEPNE`/`EPDISD` and OUT `SGONAK`/`EPDIS` waits; OUT rearm sets `CNAK` without `EPENA`; `endpoint_set_enabled` omits `SD0PID` (`DATA0`), dropping post-`SET_INTERFACE` Bulk packets after odd counts | Reproduced at `0.3.3`; `SD0PID` and teardown **confirmed on STM32H723VG silicon** |

[embassy-main]: https://github.com/embassy-rs/embassy/commit/81c866f661da0733c8bd2dcdc169420f9256dc60

## Documentation

| Read | For |
| --- | --- |
| [Device library](crates/plimsoll/README.md) | Register maps, GPIO/GPIOD startup, TIM2, USART DE and FDCAN recovery |
| [Specification claim matrix](docs/spec-claims.toml) | Machine-checked inventory of RM0468/DS13313/PM0253 claims, Kani proofs and silicon evidence |
| [Verification plan](docs/verification.md) | How to add a device, compare drivers and bound what a passing check proves |
| [Silicon findings](docs/silicon-findings.md) | STM32H723VG Rev Z hardware behaviors, silicon-confirmed Embassy bugs and Keel fixes |
| [SoC bus](docs/soc.md) | Unified `Stm32h723` memory map, pads, DMA, CAN banks, MPU and D-cache contracts |
| [L1 data cache](docs/dcache.md) | 32 KiB 4-way Cortex-M7 D-cache simulation, MPU policies, DMA bypass and maintenance ops |
| [System peripherals](docs/system-peripherals.md) | RCC/PWR clock and flash-latency rules, EXTI/SYSCFG, ADC1 and RTC backup |
| [Serial buses](docs/serial-buses.md) | SPI1–3, I2C v2 and OCTOSPI register contracts and fault injection |
| [USART3 and UART5](docs/usart-rx.md) | Full-duplex FIFOs, overrun, idle detection and DMA interaction |
| [DMA1](docs/dma.md) | Stream requests, bus grants, circular rings and transfer errors |
| [FDCAN1](docs/fdcan.md) | Message RAM, classic/FD frames, TX ACK errors and recovery |
| [USB OTG_HS](docs/usb.md) | Internal FS PHY device transfers, endpoint disabling and FIFO flush rules |
| [PWM and IWDG](docs/pwm-iwdg.md) | TIM1/3/5/12 waveforms, dead-time/MOE gating and IWDG1 windows |
| [Interrupts and SysTick](docs/nvic.md) | [NVIC](docs/nvic.md) priority arbitration and [SysTick](docs/systick.md) reload timing |
| [Extra peripherals](docs/extra-peripherals.md) | DCMI, ADC3, WWDG1, CRC, BDMA/DMAMUX2 and RTC calendar/tamper |

`cargo doc --workspace --no-deps --open` builds the API reference.

## How it fits together

A register test supplies a documented sequence of reads, writes and external events. A CPU
adapter supplies the same operations from a compiled guest. Both paths execute the same device
implementation, and the expected observations come from the hardware specification.

Start with the [device library](crates/plimsoll/README.md) and the
[verification plan](docs/verification.md).
