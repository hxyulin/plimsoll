# STM32H723 register and interrupt audit

Run from the Plimsoll root with a host Rust toolchain.

```sh
sh probes/svd-audit/run.sh
```

This isolated workspace uses the local Plimsoll library and the metadata feature of
`stm32-metapac` 21.0.0 for STM32H723VG. Cargo uses the probe's lockfile. After the first fetch,
`CARGO_NET_OFFLINE=true sh probes/svd-audit/run.sh` needs no network, Python or guest SDK.

## Findings

I2C1 has separate event and error vectors in [RM0468 Rev 3][rm] Table 140 and metapac:
IRQ **31** (`I2C1_EV`) for events and IRQ **32** (`I2C1_ER`) for `BERR` and `ARLO`.
This audit caught an initial routing bug where `BERR`/`ARLO` asserted IRQ 31 instead of IRQ 32.
That bug is now fixed in `Stm32h723` and `I2c`, and `SVD_AUDIT_STRICT=1 sh probes/svd-audit/run.sh`
passes with zero discrepancies.

## Coverage

- The fixture has 52 peripheral bases and 728 register or data offsets. Each base is checked
  against metapac, except CAN_CCU at 0x4000a800, which comes from ST's SVD and RM0468 Table 7.
  The probe reads the standalone models and all 46 blocks decoded by the SoC. BDMA and DMAMUX2
  use absolute addresses in the standalone BDMA model. ADC3, CRC, DCMI and WWDG1 expose only
  relative offsets. Their base comparison checks the two references. Plimsoll supplies no
  absolute decoder for those four. RTC calendar and backup registers have separate interfaces.
- Each sweep checks aligned words, including holes, through 0x3ff, through 0xfff for DBGMCU
  and across the 256 KiB USB window. SPI RXDR and OCTOSPI DR use bytes. Empty data ports that reject
  a read must return the state error. The audit checks the location and error in those cases.
  It also walks 10 KiB of shared FDCAN RAM and checks the core system registers separately.
- The NVIC accepts exactly the metapac vector set across all six banks. Isolated stimuli check
  every routed SoC source via the pending registers. The standalone interrupt replay has its own
  stimuli. Standalone extras expose vector constants. Their caller supplies interrupt delivery.
- All eight serial RX/TX pairs, TIM3 CH2 and UP, and all seven BDMA routes use metapac request
  IDs. RM0468 Tables 118 and 121 cover DMAMUX1 and DMAMUX2. Table 119 covers trigger inputs.
  Timer transfers run on every DMA stream. BDMA requests run on every channel.
- For RCC, the probe writes each bit separately in all nine reset and nine enable registers
  and checks the enable aliases. The chip SVD supplies masks with CPU reset and absent crypto
  blocks excluded per [DS13313][ds] Table 1. Metapac supplies the named fields used to enable,
  hold in reset and release bus peripherals. OCTOSPIM uses IOMNGR and the CCU shares FDCAN.
  DMAMUX1 channels follow the associated DMA controller. The generic H7 metapac field set
  places DFSDM1EN and DFSDM1RST at bit 28. Both Plimsoll and RM0468 §§8.7.34, 46 put them at 30.

## Reference and assumptions

[ST's STM32H723.svd][svd] in STM32H7_svd_V2.8 has device version 2.1.
The extracted numeric facts in `registers.txt` are grouped by shared register layout.
An `@` line gives a name and base. Register lines give byte offset, name and SVD reset value.
An optional fourth column gives the RM0468 Rev 3 correction. Lines starting with `!` give RCC
offset, register and writable mask. Numbers are hexadecimal. The extractor checks the source
digest and records the relevant manual sections. To reproduce with a local copy of the SVD, run
these commands in the probe directory.

```sh
python3 extract.py /path/to/STM32H723.svd | diff -u registers.txt -
```

- RCC_CR starts at 5 with HSI ready. Section 8.7.2 specifies 1 before readiness. The SVD gives
  0x83. GPIOA and GPIOB use the debug pin resets in §§11.4.1–4. The SVD inherits GPIOA across
  ports. IDR depends on the pads. The test assumes no external drivers and samples reset pulls.
- The manual resolves stale or zero SVD defaults for PWR, RCC, FDCAN, timers, CRC, RNG and USB.
  USB endpoint arrays use §§62.14.19, 54–62 directly. The SVD omits EP8, places DIEPTXF7 at
  0x12c instead of 0x11c, and overlaps some EP6/7 registers. The model follows the manual.
- [PM0253 Rev 6][pm] supplies the core register map. Table 14 selects the H72x configuration.
  RM0468 §19.1.1 gives SYST_CALIB = 0x3e8. Unknown SysTick counters reject reads. Zeroes for
  unspecified data, fault addresses, cache maintenance reads, uninitialized RAM and backup words
  describe the model's initial conditions. They make no prediction for silicon.
- These tests cover register locations, initial readbacks and selected routes. They do not
  identify swapped registers with identical resets, exercise every width or verify hardware timing.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf
[svd]: https://github.com/stm32-rs/stm32-rs/blob/master/svd/vendor/en.stm32h7-svd.zip
