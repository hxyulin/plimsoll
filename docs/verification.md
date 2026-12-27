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

## Driver and compiler comparisons

The [ST probe](../probes/st-gpio/README.md) builds [ST's STM32H7 HAL][st] with matching
CMSIS headers. The [Embassy probe](../probes/embassy-gpio/README.md) builds [Embassy][embassy]
with rustc. Both run on [Keel][keel] and check the same four GPIO effects from every initial
latch value. ST uses a multi-pin write where Embassy issues individual stores. Each probe
checks its own intermediate states so a later write cannot hide a wrong earlier one.

The [GPIOD startup probe](../probes/st-gpio-startup/README.md) runs the ST RCC macros and
GPIO driver through clock enable, reset and pin configuration. The adapter supplies two
AHB4 periods during the dummy read described in [RM0468 Rev 3 §8.5.10][rm]. It assumes
D3 is in DRun. The [proof](../proofs/gpiod.rs) varies the elapsed clocks independently.
Neither check measures instruction timing or physical pin levels.

The [compiler comparison](../probes/flux-thumb/README.md) runs the same fixed-width Rust
function through rustc and Flux’s Thumb target. Each binary must agree with the GPIO
model. The [Rust startup comparison](../probes/flux-gpio-startup/README.md) adds
integer-to-pointer casts and volatile accesses. It checks the same startup contract as
the ST probe using a separate Rust implementation.

The [interrupt replay](../probes/interrupts/README.md) exercises a CMSIS guest under Keel.
The [NVIC](nvic.md), [SysTick](systick.md) and [DMA](dma.md) models have separate register
tests and bounded proofs. The guest checks their interaction by handling a timer interrupt,
two higher-priority DMA requests and a deferred PendSV. A second trace injects a failed
DMA write and requires a complete replacement frame. It starts at a configured receiver
and uses explicit clock and request inputs. There is no timing or bus bandwidth claim.

The [Embassy USART3 probe](../probes/embassy-usart/README.md) executes the driver's
receive futures and both handlers. It enumerates single framing errors during the first poll
and separately reproduces a reserved register write, stale data after overrun and a DMA panic.
It also runs a DMA read and a transmit flush together and cancels either one.
The [USART3 model](usart-rx.md) has independent FIFO, cancellation and full-duplex proofs. A
passing replay means the recorded outcomes still reproduce, including the failures.

The [TIM2, USART transmit and FDCAN checks](../crates/plimsoll/README.md) use register
transactions and external events. They exclude the board clock tree, transceiver and motor peers.
A driver replay for each peripheral needs a separate observable contract.

## Other architectures

The [x86 comparison](../probes/rattle-x86/README.md) runs Keel-assembled traces and compares
arithmetic results, memory and defined flags with [Rattle's Lean scalar operations][rattle].
It checks a small instruction subset. It does not exercise Rattle's decoder or process runner.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf
[st]: https://github.com/STMicroelectronics/stm32h7xx-hal-driver
[keel]: https://github.com/hxyulin/keel
[embassy]: https://github.com/embassy-rs/embassy/tree/main/embassy-stm32
[rattle]: https://github.com/anthropics/rattle/tree/main/x86-model
