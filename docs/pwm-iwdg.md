# STM32H723 PWM and independent watchdog

Both models use peripheral-relative byte offsets. They accept aligned words and low
halfwords. TIM5 also accepts the upper halfword of CNT, ARR and CCR1–4. An invalid access
returns `RegisterError` before changing state. Register access consumes no clocks.

## PWM timers

Construct [PwmTimer](../crates/plimsoll/src/stm32h723/pwm_timer.rs) with a
`PwmTimerKind`. The caller supplies the clock gate, peripheral reset and pin routing.
The following register subsets use [RM0468 Rev 3][rm].

| Kind | Counter, ARR and CCR | Output channels | Reference |
|---|---|---|---|
| Tim1 | 16 bits | 1–4, gated by BDTR.MOE | [§43.3.11][tim1], §§43.4.1–2, 4–14, 16–20 |
| Tim3 | 16 bits | 1–4 | [§44.3.9][tim3], §§44.4.1–2, 4–19 |
| Tim5 | 32 bits | 1–4 | [§44.3.9][tim3], §§44.4.1–2, 4–19 |
| Tim12 | 16 bits | 1–2, no DMA | [§45.3.9][tim12], §§45.4.1–2, 4–14 |

Use CR1 (0x00) for CEN, UDIS, URS and ARPE. Set the 16-bit PSC (0x28) and ARR (0x2c).
The counter at 0x24 counts up from zero through ARR. An active ARR of zero stops counting.
Keep CNT within the active period. Use CCMR1/2 (0x18/0x1c) to select frozen output compare,
PWM mode 1 or PWM mode 2. Use CCER (0x20) for channel enables and polarity, CCR1–4
(0x34–0x40) for compares and BDTR (0x44) on TIM1 for MOE.

PSC is always buffered. ARPE and OCxPE buffer ARR and the corresponding CCR respectively.
Reads expose the programmed values. Transfer pending values before removing buffering.
Writing UG in EGR (0x14) restarts CNT and the prescaler. Like overflow, UG transfers
preloads on update. UDIS prevents updates. URS suppresses the software update flag and
its DMA requests. Clear selected SR (0x10) flags by writing zeros. DIER (0x0c) gates
interrupts and DMA independently. With CR2.CCDS set (0x04), channel DMA requests follow
updates. TIM12 reserves CCDS and the DMA enables.

`advance_clocks(n)` consumes kernel clocks and returns counts since the preceding call.
Use zero clocks to drain software events. Split calls where a DMA transfer changes the next
period. Each batch finishes before the caller services requests. A compare above ARR raises
its flag on overflow. A zero compare uses the incoming period's CCR. The model suppresses
a zero match immediately after a match at ARR per [ES0491 Rev 9 §2.14.2][errata].
The other §2.14 limitations involve external triggers, output clear or break inputs.

`channel_output(1)` reports channel 1 using active settings. The period in kernel clocks is
`(ARR + 1) × (PSC + 1)`. In active-high mode 1 the output is high while CNT is below CCR.
Mode 2 and active-low polarity each invert this level. Read `enabled` before using
`active_level` or `high_clocks`. The model excludes idle pin behavior, dead time, DMA bus
timing, complementary outputs, repetition and center-aligned counting.

The [tests](../crates/plimsoll/tests/pwm_timer.rs) compare batches with individual clock
steps for ARR 1–8, divisors 1–4 and CCR1 from zero through ARR + 1. They also cover
preload changes, partial ticks, the 48-bit maximum period and the consecutive-match erratum.

## IWDG1

[Iwdg](../crates/plimsoll/src/stm32h723/iwdg.rs) starts stopped. See
[RM0468 Rev 3 §§50.2, 50.3.3, 50.3.6 and 50.4.1–5][iwdg]. Write 0x5555 to KR (0x00)
to unlock PR (0x04), RLR (0x08) and WINR (0x10). Every other key restores protection,
including start (0xcccc) and reload (0xaaaa). A valid locked write to a protected field
succeeds without changing it. KR reads zero. Reserved bits remain diagnostic errors.

The model applies settings immediately and holds each PVU, RVU or WVU flag in SR (0x0c)
for five supplied LSI cycles, the upper bound in §50.4.4. Rewriting a busy field while
unlocked returns a state error. Do not rely on readback during synchronization on hardware.

The initial counter is 4095. A reload starts a fresh interval of
`(RLR + 1) × (4 << min(PR, 6))` cycles. A changed divider restarts its partial tick while
preserving the count. Changing WINR while running reloads the counter. The model follows
the explicit underflow rule in §50.2 and the strictly greater-than reset condition in
§50.3.3 for the boundary cases described less precisely in §§50.4.1 and 50.4.5.
WINR resets to 4095, disabling the early reset.

`advance_lsi_cycles(n)` reports a reset once and restores the initial state. Supply zero
cycles to observe a latched early feed. The caller supplies freezes and propagates resets.
The [tests](../crates/plimsoll/tests/iwdg.rs) cover all eight divider codes, protection,
independent status flags and both sides of the window boundary. [ES0491 Rev 9 §2.16.1][errata]
concerns WWDG. No hardware-start or low-power timing claim is made for IWDG.

Run `cargo test --locked -p plimsoll --test pwm_timer --test iwdg`.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[tim1]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1583
[tim3]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1684
[tim12]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1756
[iwdg]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=1932
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
