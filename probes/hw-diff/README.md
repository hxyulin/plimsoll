# STM32H723 hardware-vs-simulator differential suite & ISA fuzzer

`hw-diff` runs a bare-metal mailbox guest once on a physical STM32H723 board over SWD
(using a persistent halt-free MEM-AP bridge built on Verlet's patched `probe-rs` fork at 10 MHz
SWD, with automatic CLI `probe-rs` fallback) and runs the exact same flash image under **Keel**
(`keel-thumb-interp`) + **Plimsoll** (`Stm32h723` + `DataCache` + `Nvic` +
`extra::{Bdma, Adc3, Wwdg1}`), comparing every output bit-for-bit.

## What it verifies

1. **Deep Peripheral Differential Suites (`hw-diff periph`, 224 observations across 10 suites):**
   - `reset` (bit 0): RCC reset-value sweep across RCC, PWR, SYSCFG, GPIOD, CRC, TIM1/2/3/5/12,
     SPI1–3, I2C1, USART2/3/UART5, DMA1/2, DMAMUX1, FDCAN1–3 (`XIDAM` at `0x90`), ADC1, RNG,
     USB `GHWCFG4`, MPU, and SCB `CCSIDR`.
   - `dcache` (bit 1): real 32 KiB L1 D-cache + MPU (WB, NC, WT regions) + DMA1 M2M coherency
     (`DCCMVAC`, `DCIMVAC`, `DCCIMVAC`, `DCCISW`).
   - `dma` (bit 2): general DMA1 & DMA2 M2M transfers (8/16/32-bit, `PINC = 0` fill, 16-byte
     FIFO 8→32 packing and 32→8 unpacking, cross-SRAM AXI→SRAM1).
   - `nvic` (bit 3): `SHPR1–3`, `PRIMASK`, `BASEPRI`, `BASEPRI_MAX`, `FAULTMASK`, `STIR`,
     `PRIGROUP = 0` nested preemption, and `PRIGROUP = 7` non-preempting tail-chaining.
   - `fdcan` (bit 4): FDCAN1/2/3 internal loopback (`CCCR.TEST | MON | FDOE | BRSE`,
     `TEST.LBCK = 1`) covering 11-bit classic, 29-bit extended CAN FD+BRS, `XIDAM`, dedicated
     RX buffers (`NDAT1`, `IR.DRX`), 64-byte `STRD`/`LDRD` message RAM, and NVIC IT0 routing.
   - `deep` (bit 5): `TIM2` halfword `PSC` + 32-bit `ARR`/`CCR2`, `SYSCFG.CCCSR` CSI gating,
     `EXTI` `RTSR`/`FTSR`/`SWIER`, `SPI1` `SPE = 0` `MODF` + `SSOE`, `USART3` RS-485 DE +
     `FIFOEN`, `ADC1` `ADCALLIN`, `RNG` keyed `HTCR`, and `USB.GHWCFG4`.
   - `dma-adv` (bit 6): hardware-triggered `TIM3_UP` (`DMAMUX1` req 27) → `DMA1` Stream 4
     Double-Buffer Mode (`DBM`/`M0AR`/`M1AR`/`CT` flip) and `TIM3_CH2` (req 24) → `DMA1`
     Stream 5 Circular Mode (`CIRC` reload + `HTIF`/`TCIF`).
   - `dcache-adv` (bit 7): 5-way same-set eviction in Set 0, sub-word `STRB`/`STRH` dirty
     writeback preserving neighbors, dirty `DCIMVAC` discard, and MPU `SRD` subregion disable
     fallthrough.
   - `fdcan-tim` (bit 8): FDCAN TX FIFO (`TFQM = 0`) vs TX Queue (`TFQM = 1`) ordering,
     non-trivial `XIDAM`, `GFC` rejection, `HPMS` (`SFEC = 5`), blocking RX FIFO0 overflow
     (`IR.RF0L`), `TIM1` `BDTR.MOE` + `CC1IF`, `TIM5` halfword lane read/zeroing writes,
     hardware `CRC` (MPEG-2, Ethernet `0xcbf4_3926`, 16-bit CCITT, `IDR`), and lazy FPU
     stacking across `PendSV`.
   - `extra` (bit 9): standalone Plimsoll `extra` models verified against silicon — `BDMA` +
     `DMAMUX2` on `SRAM4`, `ADC3` wakeup/calibration/enable, `WWDG1` free-running counter +
     `EWIF` with `WDGA = 0`, and `RTC` backup registers (`BKP0R`/`BKP31R`).
2. **High-Throughput Streaming Cortex-M7 ISA Fuzzer (`hw-diff stream` & `hw-diff isa`):**
   - Shares the `#![no_std]` crate `probes/hw-diff/gen` between host and bare-metal guest.
   - `hw-diff stream` sends a 16-byte `(seed, category, count)` descriptor once per 16,384-case
     slice, boosts STM32H723 SYSCLK to 400 MHz (VOS1 + PLL1P + L1 I-cache), generates and
     executes all snippets natively on Cortex-M7 silicon in ITCM, returns 2 KiB of 64-bit FNV-1a
     chunk digests (64 cases/chunk) over the persistent MEM-AP bridge while Keel computes the
     same chunks in parallel across host CPU cores (**~40,000 end-to-end cases/s** over 10 MHz
     CMSIS-DAP SWD), and automatically bisects any differing chunk via `CMD_ISA_BATCH` for exact
     instruction disassembly and register diffs.
   - Covers 10 categories: `all`, `alu`, `dsp`, `fpu32`, `fpu64`, `mem`, `sys`, `fp-mode`
     (`FPSCR.RMode` `RN`/`RP`/`RM`/`RZ` with `VRINTR`/`VRINTX`/`VCVTR`, fixed-point `VCVT`,
     `VPUSH`/`VPOP`, `VLDMIA`/`VSTMIA`), `branch` (`TBB`/`TBH` with inline jump tables), and
     `unaligned` (`LDR`/`STR`/`LDRH`/`STRH`/`LDRSH` at unaligned DTCM offsets).

## Usage

```sh
# Build the persistent Verlet probe-rs MEM-AP bridge (optional, for ~40k cases/s + 30 ms periph):
(cd probes/hw-diff/bridge && cargo build --release)

cd probes/hw-diff/host
cargo build --release

# Offline sim-only smoke check (no board required):
./target/release/hw-diff all --sim-only --count 4096

# Flash guest once and run all 10 peripheral suites + 131,072 streaming ISA checks over SSH:
./target/release/hw-diff flash --ssh metis --probe ef1a:74e5 --speed 10000 --chip STM32H723VG
./target/release/hw-diff all   --ssh metis --probe ef1a:74e5 --speed 10000 --seed 1 --count 131072

# Run specific peripheral suites or targeted ISA categories:
./target/release/hw-diff periph --ssh metis --probe ef1a:74e5 --suites dma-adv,dcache-adv,fdcan-tim,extra
./target/release/hw-diff stream --ssh metis --probe ef1a:74e5 --category fp-mode --count 4096
```
