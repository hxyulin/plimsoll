# STM32H723 SysTick

[`SysTick`](../crates/plimsoll/src/stm32h723/systick.rs) models the Cortex-M7 system timer
described in [DS13313 Rev 5 §3.31.7][ds]. The CPU adapter supplies privileged, aligned,
little-endian word transfers at absolute addresses. The model starts disabled.

## Registers

[PM0253 Rev 6 §§4.4.1–5][pm] and [Arm DDI 0403E.e §B3.3][arm] define the register
operations and counter transitions. The calibration value comes from the part manual.

| Address | Register | Behavior |
|---|---|---|
| 0xE000E010 | CTRL | Resets to 4. Bits 0–2 control enable, interrupt requests and clock selection. A software read returns and clears COUNTFLAG at bit 16. Writes leave the flag unchanged. |
| 0xE000E014 | LOAD | Holds the 24-bit reload value. A live write takes effect at the next reload. |
| 0xE000E018 | VAL | Reads the current count. Any write clears the count and COUNTFLAG without requesting an interrupt. |
| 0xE000E01C | CALIB | Reads 0x000003E8 on the STM32H723. |

[RM0468 Rev 3 §19.1.1][calib] specifies 0x3E8 as the STM32H723 calibration for 1 ms
at 1 MHz. This takes precedence over the generic 0xC0000000 in PM0253 Table 71.
The simulation uses the raw register value and makes no inference about elapsed time.

LOAD and VAL are unknown at reset. Set LOAD, write VAL, then enable the timer.
Reading either unknown value or enabling before both are known returns
`RegisterError::State`. Reserved control and reload bits are outside the supported
subset. The model rejects a write that sets them. These diagnostics identify
unsupported operations without predicting a CPU fault.

## Clock and interrupt delivery

Pass the processor cycles and external reference edges for the same interval to
`advance(processor_cycles, reference_cycles)`. CLKSOURCE selects processor cycles when
set and reference edges when clear. [RM0468 Rev 3 §8.5.6 Figure 49][clock] shows the
reference divider on the CPU branch after D1CPRE and before HPRE. The calibration
example in §19.1.1 calls the CPU clock HCLK. A bus prescaler can make the two rates
differ. The caller supplies the divide-by-eight output and keeps its phase across
intervals. Exclude cycles gated by debug halt or low-power modes. No register access
advances the counter.

At zero the next selected edge loads LOAD. Each subsequent edge decrements the
count until zero. Only the transition from one to zero sets COUNTFLAG. A reload of
zero therefore suppresses further events once the current countdown finishes.
Clearing ENABLE freezes the count. Setting it again resumes from VAL.

A true return requests pending exception 15. It means at least one transition
occurred with TICKINT set in that interval. The caller tracks pending and active
exceptions separately. Servicing an interrupt leaves COUNTFLAG intact. Reading CTRL
and writing VAL leave an earlier pending interrupt intact. Split intervals at
register accesses and possible handler entries to preserve delivery order.

## Verification

- `cargo test --locked --test systick` runs the [register tests][tests]. A single-edge
  reference checks batches of 0 through 32 clocks for initial and new reloads up to
  eight, including counts above the new reload. Other cases cover maximum reload,
  `u64::MAX` elapsed edges, source changes, disabled counting and rejected accesses.
- `just prove-systick` runs two [Kani harnesses][proof]. The first samples zero or
  one edge on each clock for every 24-bit count and reload, control setting and
  prior flag. The second checks consecutive complete periods starting at zero for
  every reload and checks clearing VAL with every possible word.

These checks exclude the RCC clock tree, debug reads, interrupt latency and physical
timing. [ES0491 Rev 9 Table 3][errata] lists no SysTick-specific limitation for
silicon revisions A and Z.

[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf#page=43
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf#page=212
[arm]: https://developer.arm.com/documentation/ddi0403/ee/
[calib]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=731
[clock]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=332
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
[tests]: ../crates/plimsoll/tests/systick.rs
[proof]: ../proofs/systick.rs
