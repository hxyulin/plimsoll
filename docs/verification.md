# Verification plan

## What a passing test means

A result applies to a named chip or revision, a modeled subset, initial conditions and a set
of observable effects. Keep each claim as narrow as its evidence.

| Evidence | Question it answers |
|---|---|
| Register conformance | Does the model produce the documented result for this stimulus? |
| Exhaustive check or proof | Does the implementation satisfy a property for every input in the stated domain? |
| Guest replay | Does this compiled driver produce the expected effects under the modeled conditions? |
| Hardware comparison | Do observations on a specified board and silicon revision agree with the prediction? |

A passing guest replay cannot validate the model it runs on. Agreement between two drivers
can still reflect a shared misunderstanding of the hardware.

## Adding a device

1. Record the part, reference manual revision and section. Check the datasheet for pin routes
   and the errata sheet for affected revisions. Distinguish specified behavior from assumptions.
2. Write a test using literal bus addresses, access widths, inputs and expected observations.
   Derive them independently of the model, HAL headers, generated bindings and driver code.
   Include a boundary case and a configuration beyond the first driver's defaults.
3. Implement only the documented subset. Reject unsupported accesses before changing state.
   Preserve documented ignored writes and read side effects. Leave unspecified bits out of
   comparisons. Drive clocks and external inputs explicitly.
4. Exercise the same transitions through an independent reference, exhaustive enumeration or a
   proof when feasible. List the input domain and any assumptions.
5. Run a guest and record the compiler, flags, target, driver revision, initial state, stimulus,
   execution limit and observable effects. An unknown instruction or exhausted budget fails
   the replay. Check effects at observable boundaries so valid implementations can differ.
6. Compare with a board capture when timing, electrical behavior or undocumented details
   matter. Record exactly which effects the capture observes. Account for destructive reads.

For STM32H723 use [RM0468][rm], [DS13313][ds], [ES0491][errata] and the
[Cortex-M7 programming manual][pm]. Cite the revision actually used by each test.

## Integration order

- Begin with GPIO output latch changes. Test an atomic set and reset, a conflicting request,
  unrelated bits and invalid access widths. Keep pin voltage and board wiring separate.
- Compile a small probe using [ST's STM32H7 HAL][st]. Pin HAL, CMSIS Device and CMSIS Core
  from a consistent STM32CubeH7 release. Use [Keel][keel] for bounded Thumb execution.
- Exercise the same contract through [Embassy][embassy]. Check the visible state and events.
  Exact instruction sequences and the number of register reads may differ.
- Compare compiler outputs using identical fixtures. Keep the guest compiler selectable.
  A custom Rust compiler can join once it emits the required Thumb code and calling convention.
- Revisit timers, USART driver-enable timing and FDCAN recovery one contract at a time.
  Board clocks, external devices and application expectations belong in downstream scenarios.

## Other architectures

[Rattle's x86 model][rattle] separates instruction semantics from its execution environment.
Evaluate it through a small set of instruction traces with defined initial state, expected
register changes, memory effects and faults. Compare only architecturally defined outcomes.
A translation of the semantics would need its own correctness evidence. Keep that evaluation
independent of STM32 peripheral work.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf
[st]: https://github.com/STMicroelectronics/stm32h7xx-hal-driver
[keel]: https://github.com/hxyulin/keel
[embassy]: https://github.com/embassy-rs/embassy/tree/main/embassy-stm32
[rattle]: https://github.com/anthropics/rattle/tree/main/x86-model
