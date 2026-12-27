# Embassy peripheral replay on STM32H723

From the Plimsoll root, run

```sh
KEEL=/path/to/keel sh probes/embassy-peripherals/run.sh
```

Use [Keel][keel], the pinned Rust toolchain with `thumbv7em-none-eabihf`,
`arm-none-eabi-objcopy` and `shasum`. Never flash the [guest](guest.rs). It needs host
initialization, DTCM markers and simulated breakpoints.

**Passing includes reproducing failures.** The [host](driver.rs) runs each schedule at
release optimization levels `s` and `3` with LTO, one codegen unit and overflow checks.
Both builds gave the observations below with rustc 1.100.1. The [script](run.sh) prints
the compiler and image hashes. The [lockfile](Cargo.lock) pins unmodified embassy-stm32
0.6.0 with `stm32h723vg` and `exti`, embassy-usb-driver 0.2.2 and
embassy-usb-synopsys-otg 0.3.3. The guest calls the drivers directly.

## SPI1

- [Initialization][spi] writes all ones to IFCR, including reserved bits
  ([RM0468 Rev 3][rm] §55.11.7). The host requires a configuration error and retries
  only bits 11–3. No hardware effect from the reserved bits is assumed.
- Embassy programs CFG2 = 0xb4400000 with active-high SSIOP, SSM and MASTER, then
  CR1 = 1 with SSI low. The [model](../../docs/serial-buses.md) raises MODF and clears
  SPE and MASTER. Its fault test always treats low SSI as active. The [manual][ss]
  describes low internal SS in the mode fault rule and selectable polarity in CFG2
  (§§55.4, 55.11.1, 55.11.4). This is a polarity assumption to check on hardware.
  Subsequent boots treat low SSI as inactive for this configuration only. The adapter
  presents high SSI to the model and preserves low readback for the guest.
- PA5/PA7/PA6 use AF5. The peer inverts 12 34 56 hex to ED CB A9. Each SR read supplies
  8 µs at a 1 MHz serial rate. Forcing the model's internal SS low just after the first
  CSTART makes the transfer return `ModeFault`. MODF remains set. No retry is claimed.
- `new_blocking_txonly` omits PA6 but still selects full duplex. A 20-byte
  [blocking write][write] sends 20 copies of AC hex, reaches TXC and returns success
  with RXP and OVR set. A separate control changes COMM to simplex TX while SPE is
  clear before the same write. TXC sets and RXP and OVR stay clear. Only the host
  selects hardware simplex. On a full-duplex instance the same long write causes the
  next transfer and a subsequent read to return `Overrun`. Disabling SPE flushes
  the modeled FIFO but leaves OVR latched. See §§55.11–12.

## I2C1

The target at 0x35 logs address direction, bytes and STOP on PB6/PB7 AF4. After each
first write, require another write, a two-byte read and a write followed by a repeated
START and two more bytes. A STOP between the two phases fails the trace.
See [RM0468 Rev 3 §§52.4, 52.6–7][rm] and the [bus model](../../docs/serial-buses.md).

- NACK at the address or first data byte returns `Nack`. The driver clears NACKF and
  STOPF and the next transactions succeed.
- Inject BERR or ARLO just after START or after the last byte. [Embassy][errors]
  writes the corresponding ICR bit, cycles PE and returns `Bus` or `Arbitration`.
  The early injection also reaches [an extra STOP request][stop] after PE reset.
  The model has already released the bus and rejects CR2 = 0x4000 with `State`.
  STOP is a [master operation][i2c]. Only for this exact sequence the host assumes
  the idle STOP has no effect. Its silicon behavior is unverified. The late injection
  reaches the same recovery without the extra STOP. All retries succeed.
- A held BUSY prevents START. Stretching SCL allows the address but withholds TXIS.
  For each, observe 256 ISR polls, no writes between polls 128 and 256 and no data
  at the peer. Releasing the input lets the original call finish. The [timeout
  check][timeout] has no deadline without the `time` feature. A permanent hold can
  therefore keep this blocking call polling indefinitely. No budget expiry counts
  as evidence of a stall.

## OTG_HS with the internal full-speed PHY

The guest uses `usb::Driver::new_fs`, PA12/PA11, HSI48 and the real OTG_HS handler.
The host combines USBRST and ENUMDNE in `bus_reset()`. Restoring the mask between
acknowledgements exposes the second interrupt. EP0 returns the first eight device
descriptor bytes, handles the OUT status packet, accepts address 7 and configuration 1
and sends both IN status packets. This is a scripted enumeration subset. There is no
USB class stack or full descriptor walk.

- The [OTG driver][otg] clears GINTSTS with all ones, including reserved bits 17–16
  and 9–8. It also [sets MCNT to one][tx] for every IN transfer. Bit 29 is reserved
  in DIEPTSIZ0. DIEPTSIZ1 defines MCNT for periodic endpoints. Its rejection on bulk
  IN reflects the model's narrower subset. The host requires the strict configuration
  errors, then retries with just those bits removed. See [RM0468 Rev 3][usb]
  §§62.14.6, 62.14.56 and 62.14.59.
- Bulk OUT on EP1 delivers `hello`, which bulk IN echoes exactly. After completion,
  [the read path][rx] programs one more 64-byte receive and sets CNAK without EPENA.
  EPENA remains clear in the [model](../../docs/usb.md). A second OUT returns
  `State`. This is a possible rearm defect under the modeled completion semantics.
- Queue `cancel` on EP1 IN and withhold the host ACK. [Disabling][disable] writes
  SNAK and EPDIS together. No DIEPINT1 read checks INEPNE or EPDISD before TXFFLSH.
  The model completes disable synchronously, so EPENA is clear by the flush and all
  16 FIFO words become free. The driver skips the waits in §§62.14.5 and 62.15.6.
  This replay cannot establish safe teardown with real disable latency.
- In a separate boot call `endpoint_set_enabled(addr, true)` again with that transfer
  active. The driver sets SNAK without EPDIS and attempts TXFFLSH for FIFO 1 while
  EPENA is still set. The host requires `State`, two occupied FIFO words and an
  enabled endpoint. Execution ends at this rejected write. This is a repeated enable
  stimulus. Normal disable did not trigger the active-IN rejection.

## ADC, timers, EXTI and watchdog

- [ADC1](../../docs/system-peripherals.md) checks regulator enable, linear calibration
  request, ADCAL and ADEN in order. The model lacks DIFSEL, CFGR2 and ADCALLIN.
  The adapter accepts only zero for the two registers and preserves ADCALLIN in CR
  readback without modeling calibration factors. PA0 and PA3 select channels 16 and 15.
  The host checks PCSEL and rank one before each explicit conversion. The guest reads
  0x1234 and 0xabcd. Both EOC and EOS rise and the DR read clears only EOC.
  See RM0468 Rev 3 §§28.4, 28.6–7.
- [TIM1 and TIM3](../../docs/pwm-iwdg.md) use PA8 AF1 and PA6 AF2 at 1 kHz with
  25% and 75% duty. Check TIM1 MOE, both compares, the counters and rollover on the
  SoC. Its timers are private. Replay their accepted writes on two `PwmTimer` instances
  to check enabled outputs, high clocks and levels immediately around the falling edge
  and at wrap, after the first preload update. This observes the internal waveform
  before pad routing. See §§43.3.11, 43.4, 44.3.9 and 44.4.
- [EXTI0](../../docs/system-peripherals.md) wakes the PB0 rising-edge wait via IRQ 6.
  The handler masks the line and acknowledges CPUPR1. A new rising edge while masked
  leaves both CPUPR1 and the NVIC clear. Rearming for falling delivers exactly one
  more interrupt. See §§12.4, 20.5–6 and Tables 140 and 144.
- [IWDG1](../../docs/pwm-iwdg.md) receives unlock 0x5555, PR = 1, RLR = 3999 and
  start 0xcccc. The modeled initial count of 4095 expires after 32,768 LSI cycles.
  A second boot pets one cycle before expiry, twice. Each 0xaaaa reload gives 32,000
  cycles. Check the last cycle, RCC reset cause and restored reload value.
  See §§8.4.4, 50.2–4. LSI cycles are explicit even with the RTC clock disabled.

## Execution limits and fixtures

[Keel][keel] starts at the reset vector with MSP 0x20008000, copied data and zeroed
BSS. The [linker script](probe.ld) reserves the marker and scenario words below the
stack. The [SoC](../../docs/soc.md) handles RCC, power, flash configuration, GPIO,
NVIC and peripheral MMIO. HSI supplies 64 MHz. The host reads vectors from flash
at 0x08000000 and preempts at eligible instruction boundaries. Pending futures
resume only on a wake. Each marker or injection wait allows 65,536 instructions.
Unexpected accesses, panics, opcodes and exhausted budgets fail.

Startup assumes zero for SYSCFG_UR18, RCC_BDCR and RCC_AHB1LPENR. The Synopsys
code reads core offset 0x50 as GHWCFG4. The internal FS path ignores its PHY width.
The host supplies zero for this unmodeled read. See [RM0468 Rev 3][rm] §§6.8, 8.7,
12.4 and 62.14 and [DS13313 Rev 5][ds] Tables 7–8. There is no general MMIO fallback.
No board capture, electrical timing, IRQ latency or silicon revision was tested.

[keel]: https://github.com/hxyulin/keel/commit/da95381ee16403b2b10bb2787740375a3606d0e2
[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[ss]: https://docs.dirba.io/rm0468-stm32h723-733-725-735-730/55-serial-peripheral-interface-spi/
[i2c]:
  https://docs.dirba.io/rm0468-stm32h723-733-725-735-730/52-inter-integrated-circuit-i2c-interface/
[usb]: https://docs.dirba.io/rm0468-stm32h723-733-725-735-730/62-usb-on-the-go-high-speed-otg-hs/
[spi]: https://docs.rs/crate/embassy-stm32/0.6.0/source/src/spi/mod.rs#332
[write]: https://docs.rs/crate/embassy-stm32/0.6.0/source/src/spi/mod.rs#559
[errors]: https://docs.rs/crate/embassy-stm32/0.6.0/source/src/i2c/v2.rs#269
[stop]: https://docs.rs/crate/embassy-stm32/0.6.0/source/src/i2c/v2.rs#545
[timeout]: https://docs.rs/crate/embassy-stm32/0.6.0/source/src/i2c/mod.rs#247
[otg]: https://docs.rs/crate/embassy-usb-synopsys-otg/0.3.3/source/src/lib.rs#765
[rx]: https://docs.rs/crate/embassy-usb-synopsys-otg/0.3.3/source/src/lib.rs#1270
[tx]: https://docs.rs/crate/embassy-usb-synopsys-otg/0.3.3/source/src/lib.rs#1372
[disable]: https://docs.rs/crate/embassy-usb-synopsys-otg/0.3.3/source/src/lib.rs#1096
