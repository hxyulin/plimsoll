# STM32H723 camera, ADC3, watchdog, CRC, BDMA and calendar

Use the models in [stm32h723::extra](../crates/plimsoll/src/stm32h723/extra/mod.rs)
with aligned word accesses at peripheral-relative byte offsets. BDMA takes absolute
addresses because it also covers DMAMUX2. The caller owns clock gates, reset delivery,
interrupt routing and the ordering of external events. Unsupported transactions return
`RegisterError` without changing state. Hardware faults such as BDMA transfer errors
update the corresponding status registers.

These register tests target STM32H723 revision Z. Bases and IRQs follow
[RM0468 Rev 3 Tables 7 and 140][rm]. The tests make no claim about pin routing on
DM-MC02, guest replay, electrical performance or elapsed instruction time.

| Model and tests | Base | External IRQ | RM0468 Rev 3 |
|---|---|---|---|
| [Dcmi](../crates/plimsoll/tests/extra_dcmi.rs) | 0x48020000 | 78 | §§36.3.5–8, 36.3.10–11, 36.4, 36.5.1–11 |
| [Adc3](../crates/plimsoll/tests/extra_adc3.rs) | 0x58026000 | 127 | Table 242, §§29.4.6–17, 29.4.22–26, 29.4.31–33, 29.6.1–4, 6–7, 11, 15, 29.7.1 |
| [Wwdg1](../crates/plimsoll/tests/extra_wwdg.rs) | 0x50003000 | 0 | §§49.4–6 |
| [CrcUnit](../crates/plimsoll/tests/extra_crc.rs) | 0x58024c00 | — | §§21.3.3, 21.4.1–5 |
| [Bdma](../crates/plimsoll/tests/extra_bdma.rs) | 0x58025400, 0x58025800 | 129–136 | §§16.4.5–7, 16.5, 16.6.1–6, 17.3.3, 17.6.2 |
| [RtcCalendar](../crates/plimsoll/tests/extra_rtc.rs) | 0x58004000 | 41, 2 | §§51.4.4–9, 51.4.15, 51.6, 51.7.1–5, 7–10, 16, 20 |

## DCMI

Set ENABLE and CAPTURE in CR (0x00). Supply one raster with
`feed_frame(width, height, bytes)`. Each pixel occupies one byte for EDM 0 or one
little-endian halfword for EDM 1–3. Only the low 10, 12 or 14 bits are connected
([Tables 295–299][dcmi]). The first pixel occupies the least significant bits of DR
(0x28). Read DR to pop each word. Empty reads return a state error.

CWSTRT (0x20) gives the horizontal and vertical origin in pixel clocks and lines.
CWSIZE (0x24) stores each count minus one per §36.5.10. The model applies the
alignment requirement in §36.3.8 to the decoded width. It clips the crop to the
frame and rejects incomplete output words. Even an empty crop sets FRAME_RIS.
Snapshot clears CAPTURE at frame end. Continuous mode stays armed. A frame arrives
without intervening reads, so exceeding eight queued words raises OVR_RIS, clears
the FIFO and discards that frame. No DMA drain or intra-frame timing is simulated.

SR (0x04) exposes normalized sync levels and FIFO occupancy. A frame ends with both
sync signals active. Use `set_sync_levels` for physical levels between frames.
RIS, IER, MIS and write-one ICR occupy 0x08–0x14. ESCR and ESUR (0x18, 0x1c)
and PCKPOL retain configuration. The input is already sampled. Embedded sync,
pixel selection and JPEG modes are excluded.

## ADC3

[Table 242][adc] assigns VBAT/4, VSENSE and VREFINT to channels **16, 17 and 18**.
[Table 253][adcmap] reserves 0x1c, the PCSEL offset on ADC1. ADC3 rejects that
offset and channel 19. See also [DS13313 Rev 5 §§3.19–20][ds]. The three calibration
constants give the addresses of device-specific halfwords from Tables 18 and 90.
The caller supplies the actual 12-bit samples, including the divided battery sample.

1. Configure clock fields at CCR (0x308) while disabled. Enable VBATEN, TSEN or
   VREFEN in bits 24, 23 or 22 for each internal source before starting.
2. Leave deep power down and enable ADVREGEN in CR (0x08). Set ADEN in a later
   write. Regulator startup, calibration and ADEN complete immediately.
3. Configure IER (0x04), CFGR (0x0c), SMPR1/2 (0x14, 0x18) and one to four
   regular ranks in SQR1 (0x30) while enabled and idle per §29.4.10.
   ADSTART validates the whole sequence.
4. Each `complete_conversion()` samples one rank. RES selects 12, 10, 8 or
   6 bits per §29.6.4. Six-bit left alignment uses a byte per §29.4.26.
   DR (0x40) clears EOC on read. Write ones to clear flags in ISR (0x00).

CONT restarts after EOS. ADSTP stops the sequence. OVRMOD controls preservation
of unread data. OVR blocks `dma_request()` until cleared. DMA end-of-transfer
feedback, trigger timing, sampling accuracy and injected conversions are excluded.
[ES0491 Rev 9 §§2.10.7–10][es] describe revision A limitations including channel switching.

## WWDG1

CR, CFR and SR accept low-halfword or word accesses at 0, 4 and 8.
`advance_pclk_cycles` divides the supplied cycles by 4096 times two raised to
WDGTB (CFR bits 13–11). The divider starts at phase zero and runs across refreshes.
T free-runs even with WDGA clear. EWIF latches on reaching 0x40 regardless of EWI.
Writing zero to SR clears EWIF. WDGA and EWI latch until reset.

An active reload when T exceeds W, or loading T below 0x40 with WDGA set,
requests an immediate reset. Equality follows the strict greater-than comparison
in [§49.4][wwdg]. Poll with zero cycles after a write. The next decrement from
0x40 also causes reset when enabled. The call returns true once and restores
defaults. Apply `ResetCause::WindowWatchdog` externally. Assume a supply outside
the low-voltage limitation of [ES0491 Rev 9 §2.16.1][es].

## CRC

Write DR (0x00) in 8-, 16- or 32-bit transfers. High bits enter first after
REV_IN reverses bits within each selected group. Use a group no wider than the
access. CR (0x08) selects 32, 16, 8 or 7 bits and REV_OUT reverses the active
remainder. POL (0x14) accepts odd polynomials. A write to INIT (0x10) or CR.RESET
reloads the remainder while preserving IDR (0x04). Calculations complete on write.

The [CRC RevEng check values][vectors] for ASCII `123456789` include MPEG-2
0x0376e6e7 and ISO-HDLC 0xcbf43926. For ISO-HDLC use byte reversal, reverse
the output and complement the DR read in software. Tests also cover IBM-3740,
MODBUS, SMBUS, MMC and the reversal examples in [§21.3.3][crc].

## BDMA and DMAMUX2

Supply a 16 KiB SRAM4 image for each beat. [Table 6][memory] maps SRAM4 at
**0x38000000–0x38003fff**. The next byte is reserved. See also
[DS13313 Rev 5 §3.3.2][ds]. The model limits memory operands to SRAM4.
A fault on either side sets TEIF and clears EN without changing memory or CNDTR.
Clear TEIF before enabling again. Backup SRAM and other D3 targets are excluded.

ISR and IFCR are at 0x58025400 and 0x58025404. Channel x starts at
0x58025408 + 20x with CCR, CNDTR, CPAR and CM0AR in order. Select a direct
request at 0x58025800 + 4x. The [Table 121][mux] routes are as follows.

| Endpoint | RX request and address | TX request and address | RM0468 Rev 3 |
|---|---|---|---|
| LPUART1 | 9, 0x58000c24 | 10, 0x58000c28 | §§54.7.10–11 |
| SPI6 | 11, 0x58001430 | 12, 0x58001420 | §§55.11.8–9 |
| I2C4 | 13, 0x58001c24 | 14, 0x58001c28 | §§52.7.10–11 |
| ADC3 | 17, 0x58026040 | — | §29.6.15 |

Call `receive` with a request ID and input value or `transmit` for an output.
The caller owns endpoint side effects. Require one enabled route with matching
direction and fixed peripheral address. Use `memory_to_memory` for one independent
MEM2MEM beat. Both ports follow [Table 114][bdma] for alignment, truncation and
zero extension. Incremented addresses are internal. HTIF latches when the count
reaches the original count divided by two rounded down. TCIF latches at zero.
Circular mode reloads count and addresses. Normal mode leaves EN set at zero count.
Disable and program a fresh count before starting another block.

`pending_irqs()` returns one bit per channel. Priority is stored. Arbitration,
double buffering, request generation, synchronization, suspend/resume and the
simultaneous events of [ES0491 Rev 9 §§2.4.1 and 2.6][es] are outside the model.

## RTC and tamper

The [H723 register map][rtc] combines initialization, status and write-zero flag
clearing in ISR (0x0c). CR (0x08) masks interrupts. TAFCR (0x40) configures
tamper inputs. There is no separate TAMP register bank in this map.

Write 0xca then 0x53 to WPR (0x24). Enter INIT, program PRER (0x10) and set
24-hour BCD TR (0x00) and DR (0x04). The weekday runs from 1 through 7.
Year 00 is a leap year. Clear INIT to start. INITF, restart and alarm write
permission are synchronous. The model accepts a combined PRER write. Use two
writes on hardware per §51.7.5. Supply RTCCLK cycles to
`advance_rtc_clocks`. Each calendar second takes `(PREDIV_A + 1) * (PREDIV_S + 1)`
cycles. The first clock sets RSF. SSR (0x28) freezes TR and DR.
TR freezes DR. Reading DR releases both shadow values.

Program ALRMAR (0x1c) or ALRMBR (0x20) while its alarm is disabled or during
initialization. Each mask bit ignores one field. WDSEL chooses weekday matching.
Use PREDIV_S of at least 3 when matching seconds per §51.4.6. Both alarms feed
IRQ 41. `tamper(1)` and `tamper(3)` deliver qualified events to enabled inputs.
They share IRQ 2 and hold all 32 backup words at zero while either flag is set.
Use `read_backup` and `write_backup` with the current RCC for offsets 0x50–0xcc.
Calendar accesses assume the peripheral clock and DBP enabled. WPR exempts TAFCR,
backup words and ISR bits 13–8 per §51.4.8.

Timestamping, backup SRAM, subsecond alarms, EXTI routing, clock-domain delays,
debug stops and concurrent interrupts in [ES0491 Rev 9 §2.17][es] are excluded.

Run `cargo test --locked --test 'extra_*'` from the workspace root.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[memory]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=133
[bdma]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=656
[mux]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=674
[crc]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=775
[adc]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1104
[adcmap]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1197
[dcmi]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1356
[wwdg]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1926
[rtc]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1961
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[es]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
[vectors]: https://reveng.sourceforge.io/crc-catalogue/all.htm
