# STM32H723 system peripherals

Use aligned word transactions at the byte offsets below. The models return
`RegisterError` for unsupported operations before changing state. The caller owns bus
mapping, peripheral reset delivery and clock gates except for RTC backup access.
These register tests use [RM0468 Rev 3][rm]. They exclude instruction timing, board
measurements and guest replay.

## RCC and PWR

Construct [Rcc](../crates/plimsoll/src/stm32h723/rcc.rs) with the external HSE frequency
in Hz, or zero if absent. Offsets are relative to RCC at 0x58024400. PWR starts at 0x400.
The model starts after HSI becomes ready, so CR reads 5. The nominal internal sources are
64 MHz HSI, 4 MHz CSI and 48 MHz HSI48. See [DS13313 Rev 5][ds] and [§§8.5.2, 5–6, 8][pll].

| Offsets | Register subset | RM0468 Rev 3 |
|---|---|---|
| 0x00, 0x10, 0x18–0x20 | CR, CFGR, D1CFGR, D2CFGR, D3CFGR | [§§8.7.2, 6–9][rcc] |
| 0x28, 0x2c, 0x30, 0x38, 0x40 | PLLCKSELR, PLLCFGR and three PLLxDIVR | §§8.7.10–12, 14, 16 |
| 0x4c–0x58 | D1CCIPR, D2CCIP1R, D2CCIP2R, D3CCIPR | §§8.7.18–21 |
| 0x74, 0x7c–0x9c | CSR for LSI and nine peripheral reset words | §§8.7.26–35 |
| 0xd0–0xf4, 0x130–0x154 | RSR and nine enable words with C1 aliases | §§8.7.1, 38–47, Tables 61–70 |
| 0x400, 0x404, 0x40c, 0x418 | PWR CR1, CSR1, CR3 and D3CR | [§§6.8.1–2, 4, 6][pwr] |

Halfword access covers PWR, CSR and both RSR aliases. Choose the LDO supply in CR3
before changing system frequency or VOS. The first supported low-byte write fixes the
supply until power-on reset. Unsupported supply combinations return a diagnostic before
the hardware lockout described in §6.8.4. USB33RDY assumes a present supply with the
detector on. Readiness and voltage changes are immediate.

Enable the selected oscillator before enabling any PLL. Each running PLL locks its DIVM
and the common source. Writes can still change other DIVM fields. An integer PLL output
uses `source × N / (M × postdivider)`. Disabled sources or outputs yield zero. A switch to
an unavailable system source fails. Call `set_manual_ready(true)` and `complete_ready()`
to exercise oscillator and PLL readiness polling loops. `check_flash_acr(flash_acr)` checks
FLASH_ACR `LATENCY` and `WRHIGHFREQ` against HCLK and VOS per RM0468 Table 16.
`check_pll_bounds(index)` checks `PLLxRGE` and `PLLxVCOSEL` against the programmed dividers.
The model omits fractional operation, clock security and physical crystal startup delays.

`sysclk_hz` precedes D1CPRE. `hclk_hz` applies D1CPRE and HPRE, then `pclk1_hz` and
`pclk2_hz` apply the D2 APB divisors. `tim_ker_hz(kind)` uses APB2 for TIM1 and APB1
for TIM3, TIM5 and TIM12. TIMPRE selects twice or four times PCLK capped at HCLK
([Table 53][timpre]). `fdcan_ker_hz` selects HSE, PLL1Q or PLL2Q. `usb_ker_hz` selects
no clock, PLL1Q, PLL3Q or HSI48. Other supported mux fields are stored only. Frequencies
are rounded down to integer Hz before peripheral gating.

Call `warm_reset(ResetCause::IndependentWatchdog)` after IWDG1 expiry. Reset causes
accumulate per [§8.4.4 Table 52][reset] until RMVF is written through either alias.
CR3 survives the reset. Peripheral enables and resets are separate latches.
The [tests](../crates/plimsoll/tests/rcc.rs) exercise all nine pairs, three PLLs, each
APB divisor, disabled outputs and reset causes. [ES0491 Rev 9 §§2.2.4 and 2.2.6][errata]
concern LSE behavior outside this subset.

## EXTI and SYSCFG

[Exti](../crates/plimsoll/src/stm32h723/exti.rs) uses offsets from 0x58000000.
Program four port selectors per EXTICR at 0x408–0x414 ([§§12.4.2–5][syscfg]).
`set_pin_level(port, pin, high)` drives a logical input. A is 0. Inputs start low.
Routing changes alone generate no edge. Selectors follow the reference manual's
logical lines. Check package bonding separately in [DS13313 Rev 5 Table 7][pins].

Set RTSR1 (0x00) or FTSR1 (0x04) and unmask the line in CPUIMR1 (0x80).
Masked edges leave no pending bit ([§20.5 Table 144][exti]). Write one to CPUPR1
(0x88) to clear each request. Masking an existing request hides it from `pending_irqs()`
until unmasked. SWIER1 (0x08) reads zero and latches CPUPR1 only for lines with an edge
trigger enabled in RTSR1 or FTSR1 and unmasked in CPUIMR1 (§20.5.5, verified on
STM32H723VG Rev Z). Only lines 0–15 generate interrupts. See §§20.6.1–3, 18 and 20.

[Table 140][irq] assigns IRQs 6–10 to lines 0–4, IRQ 23 to 5–9 and IRQ 40 to 10–15.
The [tests](../crates/plimsoll/tests/exti.rs) check all lines and shared-vector clearing.
Events, wakeup, concurrent writes and NVIC arbitration are excluded.

## ADC1

[Adc1](../crates/plimsoll/src/stm32h723/adc.rs) uses ADC1-relative word offsets.
See [§§28.4.5–16][adc], §§28.4.23–25, 28.6.1–4, 6–8, 11, 15 and 28.7.2.

1. Configure the common CCR clock fields at 0x308 while disabled. Leave deep power
   down and enable ADVREGEN through CR (0x08). ADCAL, regulator readiness, ADEN and
   ADDIS complete immediately. Calibration has no numerical effect.
2. Set ADEN. Configure IER (0x04), CFGR resolution (0x0c), SMPR1/2 (0x14/0x18),
   PCSEL (0x1c) and one to four SQR1 ranks (0x30) while enabled and idle.
3. Set ADSTART with all ranks preselected. Each `complete_conversion()` samples the
   current `set_channel` input, keeps the selected number of most significant bits and
   raises EOSMP and EOC together. The final rank raises EOS and clears ADSTART.
4. Read DR (0x40) to clear EOC before completing another rank. ISR (0x00) clears
   selected flags on writing ones. Completion over unread data returns a state error.

All 20 logical inputs start at zero. The [tests](../crates/plimsoll/tests/adc.rs)
cover each input and a four-rank sequence. Sampling times are stored. Analog accuracy,
DMA, continuous, injected and dual operation are excluded. [ES0491 Rev 9 §2.10][errata]
includes concurrent ADC accuracy effects in §2.10.11 that require another converter.

## RTC backup

[RtcBackup](../crates/plimsoll/src/stm32h723/rtc_backup.rs) uses RTC-relative word
offsets 0x50–0xcc ([§51.7.20][rtc]). Pass the current `&Rcc` to each access.
APB4ENR.RTCAPBEN starts set. With the gate off, reads and writes return a state error.
With DBP clear, reads work and writes have no effect. The model treats DBP changes as
immediate. Hardware requires the dummy read in [§6.8.1][pwr].

Keep the same instance across system resets. Call `backup_domain_reset()` for the
separate reset event in §8.4.6. The [tests](../crates/plimsoll/tests/rtc_backup.rs)
check all 32 words. BDCR sequencing, backup SRAM, tamper and calendar functions are
outside scope, including [ES0491 Rev 9 §§2.2.1 and 2.17][errata].

Run `cargo test --locked -p plimsoll --test rcc --test exti --test adc --test rtc_backup`.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[pll]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=326
[rcc]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=362
[pwr]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=283
[timpre]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=332
[reset]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=314
[syscfg]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=530
[exti]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=751
[irq]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=732
[adc]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=984
[rtc]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1985
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[pins]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf#page=57
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
