# STM32H723VG Rev Z silicon and simulator findings

Findings collected by running [hw-conformance](../probes/hw-conformance/README.md) (244/244),
[hw-diff](../probes/hw-diff/README.md) (256/256 peripheral & ES0491 errata observations across
11 suites plus 229,376 randomized 13-category Cortex-M7 snippets at ~27–41k cases/s), and live
`libusb-1.0` host tests on a physical STM32H723VG Rev Z board (`DBGMCU_IDC = 0x1001_6483`,
`CPUID = 0x411f_c272`, 1024 KiB flash, internal LDO, verified over Horco CMSIS-DAP `ef1a:74e5`
at 10 MHz SWD and Leister Probe CMSIS-DAP `1209:0001` at 20 MHz SWD).

## Upstream Embassy driver bugs

| Crate & version | Defect | Where observed |
| --- | --- | --- |
| `embassy-usb-synopsys-otg 0.3.3` | `endpoint_set_enabled` omits `SD0PID` (bit 28) on `DIEPCTLx` and `DOEPCTLx`. After an odd number of Bulk packets (`DATA1`), `SET_INTERFACE(0)` leaves STM32 on `DATA1` while the host resets to `DATA0`, silently dropping the first post-reconnect Bulk OUT packet on STM32 and the first Bulk IN packet on macOS xHCI. | **Confirmed on STM32H723VG Rev Z silicon** (`libusb 1.0.30`) |
| `embassy-usb-synopsys-otg 0.3.3` | Active IN/OUT endpoint teardown skips RM0468 §§62.14.5, 62.15.6 (`INEPNE`/`EPDISD` waits before `TXFFLSH`; `SGONAK` -> `GOUTNAKEFF` -> `EPDIS` -> `EPDISD` -> `CGONAK` before rewriting `DOEPTSIZx`). | **Confirmed on silicon** and reproduced in [embassy-peripherals](../probes/embassy-peripherals/README.md) |
| `embassy-stm32 0.6.0` | `Spi::new_blocking_txonly` keeps full duplex, latching `OVR` on long writes; init writes reserved `IFCR` bits. | Simulation ([embassy-peripherals](../probes/embassy-peripherals/README.md)) |
| `embassy-stm32 0.6.0` | `I2c` early `BERR`/`ARLO` emits a redundant `STOP` after `PE` reset; held `BUSY` or SCL stretch polls indefinitely without `time`. | Simulation ([embassy-peripherals](../probes/embassy-peripherals/README.md)) |
| `embassy-stm32 0.6.0` | USART DMA `read_until_idle` drops framing errors and idle gaps on start, leaves old bytes after `Overrun`, panics on DMA memory error, and writes reserved `ICR` bits. (`flush()` `TC` bug fixed upstream in [#7412](https://github.com/embassy-rs/embassy/pull/7412).) | Simulation ([embassy-usart](../probes/embassy-usart/README.md)) |
| `embassy-stm32 0.6.0` | `FDCAN` buffered setup leaves a brief window before software queues install where an arriving frame clears its flag without draining the FIFO. | Simulation ([embassy-can](../probes/embassy-can/README.md)) |

## STM32H723VG Rev Z hardware behaviors caught by differential runs

Each behavior below caused an initial mismatch between Plimsoll or Keel and physical silicon and
is now modeled and regression-tested:

- **`SPI.CFG2.SSOE = 1` suppresses `MODF` even with `SSM = 1`:** Single-master mode (`SSOE = 1`)
  masks internal `CR1.SSI` mode faults on Rev Z silicon; triggering `MODF` requires `SSOE = 0`
  (fixed in `4150698`).
- **`EXTI_SWIER1` software trigger gating:** Aligned with STM32H723VG Rev Z `PR1`/`CPUPR1`
  latching (fixed in `4150698`).
- **`FDCAN` `XIDAM` reset value and internal loopback:** `XIDAM` (offset `0x90`) resets to
  `0x1fff_ffff`, and internal loopback requires `CCCR.MON | TEST` plus `TEST.LBCK = 1` (fixed in
  `2b5df54`).
- **1-beat DMA `HTIF`:** A single-beat (`NDTR = 1`) DMA transfer asserts both `HTIF` and `TCIF`
  upon completion on STM32H723VG Rev Z (fixed in `2b5df54`).
- **`TIM5` APB1 16-bit halfword writes zero the unwritten halfword:** `read16` selects the
  addressed halfword lane (`0x2c`/`0x2e`), whereas `write16` zeroes the other 16 bits of the
  32-bit register (fixed in `46bd901`).
- **`WWDG1` free-running downcounter:** Once `RCC_APB3ENR.WWDG1EN` is set, the counter runs
  continuously and latches `SR.EWIF = 1` at `0x40` even while `CR.WDGA = 0`.
- **`USB_OTG_HS.GHWCFG4` reset value:** Observed as `0xe3f0_0030` directly on STM32H723VG Rev Z.
- **`CRS.CFGR` write protection while `CRS.CR.CEN = 1` (RM0468 §9.8.2):** On Rev Z silicon,
  writes to `CRS_CFGR` (`0x4000_8404`) are silently ignored whenever `CRS_CR.CEN` (bit 5) is set;
  `CRS_CFGR` must be written while `CEN = 0`.
- **`FDCAN` pure Bus Monitoring mode ignores `TXBAR` (RM0468 §61.4.2):** When `CCCR.MON = 1`
  without internal loopback (`TEST.LBCK = 0`), writing `TXBAR` leaves `TXBRP = 0` on Rev Z
  silicon, whereas normal mode arms `TXBRP` and `TXBCR` sets `TXBCF` + `IR.TCF`.
- **ES0491 Rev 9 §2.21.3 confirmed on Rev Z:** Enabling `SPI1.IER.TXPIE` while `SPE = 0`
  immediately asserts `NVIC_ISPR` for IRQ 35 because `SR.TXP = 1` while disabled; clearing
  `SPI1.IER` requires an APB2 readback barrier before `NVIC_ICPR` (Arm AN321).
- **Cortex-M7 `BASEPRI` priority bits:** STM32H723 implements the top 4 bits (`[7:4]`); bits
  `[3:0]` read as zero (fixed in Keel `e3a4ec5b7`).
- **Cortex-M7 L1 D-cache:** Flash literal pools (`0x0800_xxxx`) allocate into L1 D-cache unless
  marked non-cacheable; victim selection uses a pseudo-random LFSR together with the hardware
  stride prefetcher, so deterministic eviction tests use the pigeonhole bound (5 distinct tags in
  one 4-way set).

## CPU emulator bug caught by streaming ISA fuzzing

- **ARMv7-M FPv5-D16 `FPNeg` NaN sign-bit flip (`VMLS`/`VNMLA`/`VNMLS`/`VNMUL`):** Caught on
  silicon by `hw-diff stream` auto-bisect at ~41,000 cases/s across 3 randomized snippets. On
  Cortex-M7, `FPNeg` flips bit 31 of `+qNaN` (`0x7fc0_0000` -> `0xffc0_0000`) before `FPAdd`,
  whereas LLVM lowered `a - (x * y)` and `a + (-(x * y))` to `fsub`, dropping the sign flip on
  NaN products. Fixed in Keel `d499eb7cd` using explicit `FPProcessNaNs` + raw XOR sign flip.
