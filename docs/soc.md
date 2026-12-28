# STM32H723 peripheral bus

[Stm32h723](../crates/plimsoll/src/stm32h723/soc/mod.rs) decodes absolute little-endian
MMIO addresses. Construct it with `Stm32h723::new(hse_hz)`. Zero means no HSE.
The default I2C target NACKs every address. SPI inputs default high. Use `with_peers`
to attach an I2C target and three SPI exchange functions in SPI1, SPI2, SPI3 order.

## Transactions and time

Use `read32` and `write32` for aligned words. The 8-bit and 16-bit methods support GPIO,
DMAMUX, serial data and NVIC lanes where implemented. Byte transfers also reach SPI,
I2C and OCTOSPI data ports. Halfwords reach `TIM2`, PWM timers, `CRC` data writes, IWDG, ADC1_DR reads and
selected RCC/PWR registers. `read64` and `write64` reach shared FDCAN message RAM.
Unsupported directions and widths return `RegisterError`.
A failed transaction leaves state intact. A DMA transfer error is a successful grant
with a hardware error flag.

[RM0468 Rev 3][rm] Table 7, §§8.5–7 and Table 140 define the address windows, gates and IRQs.
The standalone banks start clocked. Use the SoC methods to enforce RCC state.
A disabled gate blocks access with `State` and retains registers. An asserted reset
restores the selected peripheral immediately and blocks accesses until released.
Clock enables take effect synchronously. The model assumes the software has observed
the enable delay in §8.5.10. It excludes clock startup delays and low-power modes.

- `advance_us` supplies processor clocks, the divide-by-eight SysTick reference, timer
  clocks, serial samples, SPI and OCTOSPI clocks and USB elapsed time. Integer clock rates
  follow RCC selections. Fractional cycles carry across calls. LSE and I2S_CKIN are absent.
  The USB time input requires a selected, running kernel source.
- Supply ADC completion, USB host traffic, OCTOSPI responses, CAN samples and DMA grants
  explicitly. Split intervals at each required observation or service boundary.
  Large steps can combine multiple timer events into one pending interrupt.
- Bus transactions and event methods update the NVIC. After changing a model directly,
  call `refresh_interrupts`, `select(primask)` or `select_masked(primask, faultmask, basepri)`.
  Use `nvic.accept`, `nvic.accept_masked`, `nvic.complete` and `nvic.tail_chain` at handler
  boundaries. Clearing a peripheral flag deasserts its line. The NVIC retains already pending
  requests per [PM0253 Rev 6][pm] §§4.2–4. `SHPR1`–`SHPR3` and full `ICSR` (`VECTACTIVE`,
  `RETTOBASE`, `VECTPENDING`, `ISRPENDING`) are mapped on the bus.
- `advance_lsi_cycles` drives IWDG independently. A debug halt and DBGMCU_APB4FZ1 bit 18
  together freeze it. Underflow and keyed AIRCR.SYSRESETREQ invoke `warm_reset`.
  RTC backup words, debug configuration, external GPIO drives and attached peers survive.
  RCC accumulates reset flags. See RM0468 §§6.8, 8.4, 50.4, 51.7.20 and 65.5.7.

## Pads and serial traffic

GPIOA–H occupy 0x58020000 through 0x58021FFF with stride 0x400. Ports and pins are
zero-based. GPIOA and GPIOB retain their distinct debug-pin reset defaults.
`set_external` supplies a strong drive or releases it with `None`. An open-drain high
releases the pad. Strong drivers override weak pulls. Opposing strong levels report
`PinLevel::Contention` and reject IDR reads. EXTI retains its last valid level during
contention. Analog and floating inputs sample low. Changes to GPIO configuration and
drivers update EXTI history. No analog thresholds or slew delays are modeled.
See RM0468 §§11.3–4, 12.4, 20.5–6 and Table 90.

[DS13313 Rev 5][ds] Table 8 gives the selected alternate functions.
RM0468 Tables 7, 118, 140 and 418 and §§53.5.4–7, 53.5.19–20 and 53.8 cover the ports.

| Port | Base | RCC enable and reset bit | IRQ | RX / TX request | TX pin | DE pin |
|---|---|---|---|---|---|---|
| USART1 | 0x40011000 | APB2 4 | 37 | 41 / 42 | PA9 AF7 | |
| USART2 | 0x40004400 | APB1L 17 | 38 | 43 / 44 | PD5 AF7 | PD4 AF7 |
| USART3 | 0x40004800 | APB1L 18 | 39 | 45 / 46 | PD8 AF7 | PB14 AF7 |
| UART5 | 0x40005000 | APB1L 20 | 53 | 65 / 66 | PC12 AF8 | |
| UART7 | 0x40007800 | APB1L 30 | 82 | 79 / 80 | PE8 AF7 | |
| UART8 | 0x40007C00 | APB1L 31 | 83 | 81 / 82 | PE1 AF8 | |
| UART9 | 0x40011800 | APB2 6 | 155 | 116 / 117 | PD15 AF11 | |
| USART10 | 0x40011C00 | APB2 7 | 156 | 118 / 119 | PE3 AF11 | |

`serial_input(base, event)` injects a completed observation after the input mux.
FIFO mode holds 16 characters plus RDR or the transmit shifter. The 17th receive
sets RXFF. The 18th sets ORE and preserves earlier bytes. Frame8E2 checks even parity
and the first stop bit. Fault samples set flags without supplying DMA data.
IDLE follows a received character and one idle frame or an explicit idle event.
The transmitter uses 16 samples per bit. `serial.take_tx(base)` consumes a completed
character independently of pad routing. DEM selects DE and DEP reverses its polarity.
DEAT and DEDT surround a burst. A write during release waits through both guards.
GPIO observes the output at the end of each step. Sub-step transitions require smaller
steps or direct `advance_samples` calls followed by a refresh.

## DMA

DMA1 at 0x40020000 uses streams 0–7 and IRQs 11–17, 47. DMA2 at 0x40020400 uses
streams 8–15 and IRQs 56–60, 68–70. DMAMUX1 channel n is at 0x40020800 + 4n.
Each group uses its controller's AHB1 gate. See RM0468 §§2.1–2, 15.3–5, 17.4–6
and Tables 98, 118 and 140.

Call `pump_dma(&mut memory)` for one grant. It returns false when idle. The model
uses highest PL then lowest global stream number for simultaneous requests across
both controllers. This shared ordering is a simulation choice. Each enabled request
ID must be unique. The serial endpoints require TRBUFF per [ES0491 Rev 9][errata]
§§2.5.1 and 2.19.3. TIM3_CH2 and TIM3_UP (24 and 27) feed TIM3_CCR2 at 0x40000438.
Service each event before advancing the next period when preload timing matters.
Other endpoints can supply explicit `dma.receive` or `dma.transmit` grants.

DMA1/DMA2 support 8-, 16- and 32-bit transfers (`PSIZE`/`MSIZE`), peripheral increment
(`PINC`), double-buffer mode (`DBM`, `M1AR`, `CT`), memory-to-memory streams (`DIR = 10`,
serviced by `pump_m2m` and `pump_dma`), 16-byte FIFO packing/unpacking (`FCR.DMDIS`, `FTH`,
`FS`, `FEIF`) with burst validation, and generic `receive_beat`/`transmit_beat` helpers for
SPI1–3 and ADC1 request IDs. For odd counts the model assumes HTIF after floor(N/2) transfers,
with no HTIF for a single beat. Use [DataCache](dcache.md) alongside `DmaMemory` when testing
L1 D-cache coherency and dirty-line eviction.

Implement `DmaMemory` for the board mapping. Each callback sees an absolute address
and a one- or two-byte slice. Return false without changing memory on a failed access.
The model admits AXI SRAM with the default 320 KiB split, SRAM1/2, SRAM4 and reads
from up to 1 MiB of internal flash. The callback must enforce the actual device size
and mapped subset ([DS13313 Rev 5][ds] §3.3). ITCM, DTCM, misaligned halfwords and
other unmapped addresses fail before the callback. A fault sets TEIF, clears EN
and leaves NDTR unchanged. RX has consumed the character. A failed TX read leaves
the peripheral untouched.

## CAN

FDCAN1, FDCAN2 and FDCAN3 use 0x4000A000, 0x4000A400 and 0x4000D400.
Their IRQ pairs are 19/21, 20/22 and 159/160. The CCU at 0x4000A800 records
configuration, watchdog and interrupt enables. Oscillator calibration is excluded.
All three controllers address the same 10 KiB at 0x4000AC00 through 0x4000D3FF.
RAM starts zeroed by assumption. Layout overlaps are visible to filters, receive
writes and pending transmissions. Bounds are checked at element access.

Use bus numbers 1–3. Supply nominal samples through `can_bits`, a single-controller peer
through `arbitrate` / `arbitrate_wire`, or arbitrate across N simulated boards with `CanBus`.
Standard (11-bit) and extended (29-bit, `XIDFC`/`XIDAM`/`GFC.ANFE`) frames follow ISO 11898-1
arbitration ordering (lower 11-bit base wins; standard beats extended on equal base ID).
Dedicated TX buffers (`TXBC.NDTB`) and dedicated RX buffers (`RXBC`, `NDAT1`/`NDAT2`,
`IR.DRX`) work alongside FIFO/Queue mode. `DBTP.TDC` and aligned 64-bit message RAM transfers
are supported. `tx_ack_error` increments `ECR.TEC` to the Error-Passive ceiling (128) without
driving Bus-Off, while `tx_bit_error` drives Bus-Off past 255. After INIT clears, 129 groups of
11 recessive samples and one more bit permit a retry.
See RM0468 §§61.4.1–3, 61.4.18–21, 61.5 and 61.7 and ES0491 §2.22.

## Startup and core registers

- `system.mpu.region` resolves the highest enabled region with subregion exclusions.
  `allows` evaluates AP, XN and privileged background access for a single address.
  `is_cacheable` evaluates Normal Cacheable vs Non-Cacheable / Device regions with the
  PM0253 Table 15 default map. `system.check_dma_coherency` checks DMA buffers against
  ITCM/DTCM reachability, D2 SRAM1 clocking, full 256×4 `DCISW` L1 D-cache invalidation
  before `CCR.DC`, and cacheability (`CacheHazard`). The part has 16 regions
  ([DS13313 Rev 5][ds] §3.2). See [PM0253 Rev 6][pm] §§4.5–6 and Tables 91–93.
- SCB records CPACR, CCR, SHCSR, AIRCR grouping, cache selection, the 256×4 `DCISW`/`DCCISW`
  invalidation bitmap, and the last maintenance write across `ICIALLU`, `DCIMVAC`, `DCISW`,
  `DCCMVAC`, `DCCSW`, `DCCIMVAC` and `DCCISW`. Attach [DataCache](dcache.md) to simulate real
  32 KiB 4-way cache lines and dirty write-back against DMA backing RAM. Fault address latches
  and write-one-to-clear status are externally stimulated. CCSIDR uses the 32 KiB encodings
  from PM0253 Table 81. See §§4.3, 4.5, 4.7–8.
- `CRC` (`0x5802_4c00`, AHB4ENR bit 19), `SYSCFG_CCCSR`/`UR18`, `RCC_BDCR`/`AHB1LPENR`,
  `RNG` (`CONDRST` + keyed `HTCR`), `CRS`, `OCTOSPIM` and `FLASH_ACR` are mapped directly on
  the bus. See RM0468 §§4.9.1, 8.7, 9.8, 12.4, 21.4, 26.5 and 39.7.

## Verification

Run `cargo test --locked --test soc_peripherals --test soc_bus`.
The [bank tests](../crates/plimsoll/tests/soc_peripherals.rs) use literal addresses
and stimuli. The [bus tests](../crates/plimsoll/tests/soc_bus.rs) exercise clock and
reset boundaries, routing, DMA grants and interrupt selection. These checks cover
register behavior. Guest replay and board comparisons remain separate work.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf
[errata]: verification.md#adding-a-device
