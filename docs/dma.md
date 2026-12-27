# STM32H723 DMA1 stream 0

[`Dma1Stream0`](../crates/plimsoll/src/stm32h723/dma.rs) models USART3 receive requests
through DMAMUX1 channel 0. Each call to `usart3_rx` supplies one request and the byte in
USART3_RDR. The stream uses DMA flow control, direct mode and single-byte transfers.
The caller provides clocked devices, a configured receiver with DMAR set and a memory
bus. Use [USART3 FIFO reception](usart-rx.md) to derive requests from received characters.

## Register contract

Use absolute little-endian addresses from [RM0468 Rev 3 Table 7 and §2.4][map].
DMA registers accept aligned words. DMAMUX1 also accepts aligned halfwords and bytes.
Unsupported accesses and configurations return `RegisterError` before changing state.

| Address | Register | Supported behavior |
|---|---|---|
| 0x40020800 | DMAMUX1_C0CR | Request 45 selects USART3 RX. Zero disconnects the stream. EGE can be set with NBREQ and SE at zero. |
| 0x40020000 | DMA1_LISR | Read the sticky stream 0 event flags. |
| 0x40020008 | DMA1_LIFCR | Write ones to clear individual flags. The full stream mask is 0x3D. |
| 0x40020010 | DMA1_S0CR | EN, interrupt enables, MINC, CIRC, priority and TRBUFF. |
| 0x40020014 | DMA1_S0NDTR | 16-bit count. Reads show remaining bytes. |
| 0x40020018 | DMA1_S0PAR | Source address 0x40004824 for USART3_RDR. |
| 0x4002001C | DMA1_S0M0AR | Programmed destination base. Incrementing the working pointer leaves this register unchanged. |
| 0x40020024 | DMA1_S0FCR | Direct mode. Reset value 0x21. FIFO threshold and interrupt enable read back. |

[Tables 98 and 118][mux] map request 45 to USART3 RX and DMAMUX1 channel 0 to DMA1
stream 0. See also §§17.4.4 and 17.6.1 for request selection and access widths.
The optional event output from EGE has no connected consumer (§17.4.4).
The [USART DMA protocol][usart] and §53.8.12 define the RDR source.

A four-byte reception can start with request 45, PAR 0x40004824, M0AR 0x30000000,
NDTR 4 and CR 0x0010041D. This selects memory increment and interrupts on transfer
error, half transfer and completion. Set CIRC (bit 8) to reuse the same buffer.
D2 SRAM1 spans 16 KiB from 0x30000000 ([DS13313 Rev 5 §3.3.2][ds]). The memory
callback receives an absolute address and byte and must enforce the board's address
map. A callback returning false represents a failed write and must leave memory intact.

## Transfer boundaries

- With the stream disabled, the request disconnected or the count at zero, the model
  declines the request and never calls the bus. Otherwise it acknowledges the source,
  attempts one destination write and decrements the count on success. MINC advances
  the destination by one byte per successful transfer ([§§15.3.4, 15.3.9][dma]).
- Halfway sets HTIF0 (0x10). Completion sets TCIF0 (0x20). Normal mode clears EN.
  Circular mode reloads the programmed count and reuses the initial base. Software
  disabling the stream between requests sets TCIF0 and preserves the remaining count.
  Clear all flags before re-enabling. A fresh enable reloads the programmed count.
  Rewrite the count and base to resume at a different position
  ([§§15.3.10, 15.3.14–16, 15.3.19, 15.5.6][completion]).
- A failed destination write sets TEIF0 (0x08) and disables the stream. The request
  was already acknowledged on the peripheral side. The model keeps the pre-write
  count on failure. Software should reprogram the stream for recovery. The proof
  makes no claim about the hardware's residual count on a fault.
- The external IRQ 11 level is the OR of enabled HTIF0, TCIF0 and TEIF0 flags.
  Status reads leave them set. Clearing one leaves any others asserted
  ([§§15.3.20, 15.4 and 15.5.1–10][flags], [Table 140][irq]).
- While enabled, NDTR, PAR, M0AR, PL and MINC are protected (§§15.5.5–8).
  A stop store can clear EN and TRBUFF while leaving PL and MINC intact. The model
  accepts interrupt enable updates and rejects live changes to CIRC or clearing
  TRBUFF while continuing a transfer.
  FIFO status reports empty between beats. No FIFO overrun or direct mode error
  can arise without overlapping requests.

## Errata and limits

[ES0491 Rev 9 §2.5.1][errata] covers a possible lockup under concurrent serial DMA
traffic on revisions A and Z. [RM0468 Rev 3 §15.5.5][trbuff] requires CR bit 20
(TRBUFF) for USART transfers. The model rejects enabling a stream without this
workaround. It does not predict the occurrence or timing of a lockup. DMAMUX
synchronization and request generation are excluded, so §2.6's coincidence cases
are outside the model.

The model accepts even counts including zero. It rejects odd counts because the
manual does not specify how to round the half-transfer boundary. It rejects
incrementing ranges that wrap the 32-bit address space. Priority is stored, but
this single-stream model has no arbitration, bus contention, bursts, FIFO mode,
double buffering, cache coherence, serial line timing or peripheral errors.

## Checks

Run `cargo test --locked --test dma` for [register tests](../crates/plimsoll/tests/dma.rs).
They include three circular passes for every even count from 2 to 64 and all four
half/complete interrupt masks, plus an artificial bus covering the top of the
32-bit address space. Run `just prove-dma` for the [Kani harness](../proofs/dma.rs).
It checks a two-byte block with arbitrary data, nonwrapping bases, increment and
circular settings, write outcomes, interrupt masks and write-one-to-clear requests.
This is a bounded contract for the selected configuration.

[map]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=137
[mux]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=674
[usart]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2098
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
[dma]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=616
[completion]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=628
[flags]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=632
[irq]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=733
[errata]: https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf#page=11
[trbuff]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=637
