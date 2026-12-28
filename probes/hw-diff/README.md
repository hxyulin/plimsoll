# STM32H723 hardware-vs-simulator differential suite & ISA fuzzer

`hw-diff` runs a bare-metal mailbox guest once on a physical STM32H723 board over SWD
(`probe-rs`, locally or via multiplexed `--ssh <host>`) and runs the exact same flash image
under **Keel** (`keel-thumb-interp`) + **Plimsoll** (`Stm32h723` + `DataCache` + `Nvic`),
comparing every output bit-for-bit.

## What it verifies

1. **Deep Peripheral Differential Suites (`hw-diff periph`, 158 observations):**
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
2. **Cortex-M7 ISA Differential Fuzzer (`hw-diff isa`):**
   - Generates deterministic seeded batches of 1–4 instruction Thumb-16, Thumb-32, ARMv7E-M DSP
     (`QADD`/`QSUB`/`QDADD`/`QDSUB`, all 36 parallel arithmetic ops, `SSAT16`/`USAT16`, `SEL`,
     `USAD8`/`USADA8`, signed DSP multiplies), FPv5-D16 (`f32` and `f64`, `VMINNM`/`VMAXNM`,
     `VRINT*`, `VSEL`, `VFNM*`, `VCVT*`), memory (`LDR*`/`STR*`/`LDRD`/`STRD`/`LDREX`/`STREX`/
     `CLREX`/`VLDR`/`VSTR`), and system (`MRS`/`MSR` `APSR`/`BASEPRI`/`BASEPRI_MAX`, `CBZ`/`CBNZ`,
     `B<cond>`) snippets.
   - Executes each snippet in ITCM (`0x0000_0000`) via a zero-clobber trampoline on both physical
     Cortex-M7 silicon and Keel, diffing `r0..r12`, `APSR` (NZCVQ + GE), `s0..s31`, `FPSCR`
     (NZCV + RMode), `BASEPRI`, `FAULTMASK`, and 64 bytes of scratch DTCM.

## Usage

```sh
cd probes/hw-diff/host
cargo build --release

# Offline sim-only smoke check (no board required):
./target/release/hw-diff all --sim-only --batches 2 --cases 16

# Flash guest once and run everything against a remote STM32H723VG board over SSH:
./target/release/hw-diff flash --ssh metis --probe ef1a:74e5 --chip STM32H723VG
./target/release/hw-diff all   --ssh metis --probe ef1a:74e5 --seed 1 --batches 30 --cases 32

# Run a single peripheral suite or ISA category:
./target/release/hw-diff periph --ssh metis --probe ef1a:74e5 --suites dcache,fdcan
./target/release/hw-diff isa    --ssh metis --probe ef1a:74e5 --category dsp --batches 20 --cases 32
```
