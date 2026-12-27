# Nested interrupt and DMA replay

The [guest](probe.c) uses ST's CMSIS headers for SysTick, NVIC, PRIMASK and IPSR.
It programs DMA1 stream 0 and DMAMUX1 channel 0 directly. The [host](driver.rs) runs
the compiled Thumb instructions against the [interrupt subsystem][model]. It supplies
external events at observed memory writes. It never invokes a handler directly from C.

## Run

Use the [STM32CubeH7 v1.12.1 inputs](../st-gpio/README.md) and
[Keel with system exceptions][keel]. The [runner](run.sh) checks the same file hashes
as the ST GPIO replay. Set `STM32CUBE_H7` to a matching local source tree to skip the
downloads. Use either command from the Plimsoll root.

```sh
KEEL=/path/to/keel just interrupts
KEEL=/path/to/keel nix shell nixpkgs#gcc-arm-embedded -c just interrupts
```

Arm GNU GCC 15.3.1 builds for Cortex-M7 in Thumb mode at `-O0` and `-O2`.
The guest uses no C runtime, initialized data or zero-fill section. Each execution has
a 4,096-instruction budget. A non-42 breakpoint, unknown instruction, unsupported bus
access or exhausted budget fails the test.

## Scenario

The [linker script](probe.ld) puts an initial MSP and reset vector at the start of
flash. The host reads those two words at 0x08000000. This assumes flash boot and
omits the chip's boot selection logic. The [entry stub](start.S) calls the probe, then
stops after its stack frame is gone. The guest uses 4 KiB of DTCM at 0x20000000,
a four-byte DMA window in AHB SRAM1 at 0x30000000 and no cache. The port, mux, DMA
and memory clocks are already running. USART3 is already configured for DMA reception.

1. The guest sets PRIMASK, relocates VTOR to 0x08000400 and configures a four-clock
   SysTick period. It programs priorities 2, 8 and 15 for DMA, SysTick and PendSV.
2. After guest event 1, the host advances SysTick by three processor clocks and then
   one more. The guest reads COUNTFLAG and sees the pending request while masked.
   It records event 2 and unmasks interrupts. The CPU enters vector 15.
3. SysTick pends PendSV. Events 3 and 5 trigger the first and second pairs of USART3
   requests. The DMA interrupt preempts SysTick at half transfer and completion.
   Its handler checks IPSR 27, active state and transfer status. It acknowledges
   each flag before exception return.
4. A second run rejects the third DMA write. The guest acknowledges the transfer
   error, discards the partial frame and arms the stream again. A fresh frame
   replaces the old bytes. The host checks both the partial memory image and the
   replacement. This is one explicit application recovery policy.
5. After validating all four bytes, SysTick returns. PendSV runs last. The host
   checks the entire event and exception trace, empty pending state, cleared DMA
   flags, zero transfer count and restoration of the initial stack pointer.

A separate regression checks an inaccessible vector and an even handler address.
The request remains pending until entry succeeds. The host reports a diagnostic
for these cases. Hardware fault escalation is outside scope.

Two negative controls distinguish priority and acknowledgement errors. Assigning
DMA priority 8 blocks preemption of the waiting SysTick handler. Omitting the half-transfer
flag clear gives a second event 4 before event 5. Both violate the expected trace.

## Scope

See [PM0253 Rev 6 §§2.4, 3.12.6, 4.2–4][pm] for exception and timer behavior and
[RM0468 Rev 3 Tables 7, 98 and 140][rm] for memory, request and vector assignments.
The DMA setup uses the [ES0491 Rev 9 §2.5.1 workaround][errata]. See the separate
[NVIC](../../docs/nvic.md), [SysTick](../../docs/systick.md) and
[DMA](../../docs/dma.md) contracts for their evidence and exclusions.

The host samples pending interrupts at instruction boundaries. The guest observation
word at 0x20000000 orders inputs. It is ordinary test RAM, with no device-side
semantics. No CPU cycle estimate drives SysTick. Clock edges and DMA requests are
explicit inputs. The replay excludes line timing, cache maintenance, bus arbitration,
instruction latency, late arrival and tail-chaining costs.

[model]: ../../crates/plimsoll/src/stm32h723/interrupts.rs
[keel]: https://github.com/hxyulin/keel/commit/0e74c156417248b8b985308ae88ecfbedaf295c3
[pm]: https://www.st.com/resource/en/programming_manual/DM00237416.pdf#page=42
[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=732
[errata]: https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf#page=11
