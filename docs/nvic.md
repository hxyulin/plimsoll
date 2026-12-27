# STM32H723 interrupt controller

[`Nvic`](../crates/plimsoll/src/stm32h723/nvic.rs) models 137 wired external interrupt
positions, PendSV and SysTick. It takes privileged little-endian bus transactions at
absolute addresses. A fresh controller starts in Thread mode with no active, pending or
enabled external interrupt. Priorities and the grouping field start at zero.

## Vector map

[RM0468 Rev 3 §19.1, Table 140][vectors] numbers external lines from 0 through 162.
The family table has gaps. [DS13313 Rev 5 Table 1][device] excludes CRYP and OTFDEC1/2
on the H723, removing IRQs 79, 151 and 152. IRQ 80 remains connected to the RNG.
The position range therefore exceeds the family maximum of 140 populated channels.
Combine shared sources with logical OR before sampling a line.

The vector index is 16 plus the external position. DMA1 stream 0 uses position 11 and
vector 27. TIM2 uses position 28 and vector 44. PendSV and SysTick use vectors 14 and 15.
[ES0491 Rev 9][errata] lists no exception to the modeled NVIC rules on silicon A and Z.
Peripheral errata that affect whether a source asserts belong to the source model.

## Register transactions

The [NVIC register descriptions in PM0253 Rev 6 §§4.2.2–9][nvic] and
[system registers in §§4.3.3, 4.3.5 and 4.3.8][scb] define these operations.
Banked registers use six 32-bit words with 32 external positions per word. Priorities
also accept naturally aligned bytes and halfwords. Only bits 7–4 of each priority byte
are implemented ([DS13313 §3.14][levels] and RM0468 §19.1).

| Address | Register | Effect |
|---|---|---|
| 0xE000E100, 0xE000E180 | ISER, ICER | Ones enable or disable individual lines. Reads return enables. |
| 0xE000E200, 0xE000E280 | ISPR, ICPR | Ones set or clear pending bits. Reads return pending bits. |
| 0xE000E300 | IABR | Reports every active external handler, including suspended handlers. |
| 0xE000E400 + IRQ | IPR | One priority byte per position. |
| 0xE000EF00 | STIR | A privileged word write pends one external interrupt. |
| 0xE000ED04 | ICSR | Pend and clear SysTick or PendSV. Read pending and active exception status. |
| 0xE000ED0C | AIRCR | A write with key 0x05FA changes PRIGROUP. The read key is 0xFA05. |
| 0xE000ED22, 0xE000ED23 | SHPR3 | PendSV and SysTick priority bytes. |

ICSR.VECTPENDING reports the highest priority enabled pending exception, independent
of PRIMASK and current execution priority. ISRPENDING reports any pending external
interrupt, even when its enable is clear ([Armv7-M DDI 0403E.e §B3.2][arm]).
VECTACTIVE reports the current exception number. RETTOBASE is set in Thread mode and
in the outermost handler. Write-only clear bits read as zero by convention. The model
rejects simultaneous set and clear for one source because PM0253 Table 53 leaves the
effect unpredictable. It also rejects requests for unwired sources, unsupported
registers and nonzero reserved controls. These errors are simulation diagnostics.
They do not imply hardware bus faults.

## Sampling and arbitration

1. Use `pend` for a pulse. Use `set_level` to sample a combined peripheral line.
   A rising edge latches a request even when disabled or active. Repeated samples
   of a held level do not generate additional edges.
2. Call `select(primask)` at an instruction boundary. PRIMASK blocks all modeled
   exceptions. Lowest numerical priority wins, then lowest vector index. Only a
   strictly higher group priority may preempt the active handlers. PRIGROUP 0–3
   uses all four bits for preemption. Values 4–7 leave three, two, one or zero
   preemption bits respectively. See [PM0253 §§2.4.5–6][priority] and Table 56.
3. Fetch the vector and enter the CPU handler before calling `accept` with the
   selected exception and the entry mask. Keep inputs unchanged between selection
   and acceptance. A failed CPU entry leaves the pending request intact.
4. Resample the line after any peripheral acknowledgement and before `complete`.
   A level still asserted at return becomes pending again. A pending pulse remains
   latched if the line falls. ICPR cannot clear a request held high. See
   [PM0253 §4.2.9][signals].

The model assumes BASEPRI and FAULTMASK are clear. It excludes fault handlers, NMI,
SVCall, debug, sleep, late arrival during stacking and cycle costs of entry, return and
tail chaining. The [interrupt subsystem](../crates/plimsoll/src/stm32h723/interrupts.rs) owns vector
relocation. The CPU adapter owns stacking and exception return.

## Evidence

Run `cargo test --locked -p plimsoll --test nvic`. The [register tests][tests] cover
all 240 candidate external positions and exhaust all 2,048 combinations of the two
implemented priority nibbles for DMA1 stream 0 and SysTick and eight grouping settings.
They also exercise a three-deep interrupt stack and acknowledgement before return.

Run `just prove-nvic` for the [bounded Kani proof](../proofs/nvic.rs). DMA1 stream 0
is active and SysTick becomes pending. For all 256 values of each priority byte, all eight
PRIGROUP settings and either PRIMASK value, the check compares SysTick eligibility
with a table of group masks. It clears the pending tick, samples the final DMA level
and checks whether DMA is selected after return. The proof fixes the initial state and
operation sequence. It excludes CPU stacking, peripheral acknowledgement latency and
other sources.

[vectors]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=731
[device]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf#page=17
[levels]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf#page=31
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
[nvic]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf#page=184
[scb]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf#page=194
[priority]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf#page=43
[signals]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf#page=190
[arm]: https://developer.arm.com/documentation/ddi0403/ee/
[tests]: ../crates/plimsoll/tests/nvic.rs
