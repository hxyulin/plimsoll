# STM32H723 DMA1 with USART3 and UART5

[`Dma1`](../crates/plimsoll/src/stm32h723/dma.rs) models eight direct-mode streams with
DMA flow control and single-byte transfers. `Dma1Stream0` remains an alias. Its
`irq_asserted()` reports stream 0. [Interrupts](../crates/plimsoll/src/stm32h723/interrupts.rs)
connects all eight lines to the NVIC and supplies the [USART3 FIFOs](usart-rx.md).
The caller supplies clocks, memory and explicit grants.

## Requests and grants

Call `grant_dma(read, write)` once per bus opportunity. The largest PL wins.
The lower stream number wins a tie ([RM0468 Rev 3 §15.3.6][dma]). The call returns false
when no request is eligible. Requests from both ports compete. A granted beat invokes exactly one memory callback.

- Request 45 needs DMAR and a queued RX character. DIR = 00 reads USART3_RDR at
  0x40004824. The write callback takes an absolute address and byte.
- Request 46 needs DMAT, an enabled transmitter and TXFNF. DIR = 01 reads one byte from
  the absolute address supplied to the read callback and writes USART3_TDR at 0x40004828.
  A full FIFO stalls the stream. DMA completion can precede USART TC by many frames.
  See [§§53.5.19, 53.8.4, 53.8.9, 53.8.12–13][usart].
- Request 65 needs DMAR and a queued UART5 character. DIR = 00 reads UART5_RDR at 0x40005024.
- `service_usart3_dma` and `service_uart5_dma` offer only that port's RX. `usart3_rx` bypasses the receiver entirely and supplies
  the request and character directly. Use the arbitrated call for competing requests.

**Atomic grant assumption.** Direct mode preloads one TX item ([§15.3.14][dma]).
The model combines that read and the peripheral write at the grant boundary. It assumes
stable source bytes until then and no outstanding accesses at cancellation. It cannot
predict early read faults, preloaded data surviving a stop or bus timing.

## Register contract

Use absolute little-endian addresses from [RM0468 Rev 3 Table 7 and §2.4][map].
DMA registers accept aligned words. DMAMUX1 also accepts aligned halfwords and bytes.
Unsupported accesses and configurations return `RegisterError` before changing state.

Stream n uses DMAMUX1 channel n at 0x40020800 + 4n. Add 0x18 times n to each
stream register address below. Streams 0–3 use LISR/LIFCR. Streams 4–7 use HISR/HIFCR
at 0x40020004/0x4002000C. In either bank shift the stream 0 mask left by 0, 6, 16
or 22 bits respectively ([§§15.5.1–10][flags]). IRQs in stream order are
11, 12, 13, 14, 15, 16, 17 and 47 ([Table 140][irq]).

| Address | Register | Supported behavior |
|---|---|---|
| 0x40020800 | DMAMUX1_C0CR | 45 selects USART3 RX, 46 selects USART3 TX and 65 selects UART5 RX. Zero disconnects the stream. EGE can be set with NBREQ and SE at zero. |
| 0x40020000 | DMA1_LISR | Read the sticky stream 0 event flags. |
| 0x40020008 | DMA1_LIFCR | Write ones to clear individual flags. The full stream mask is 0x3D. |
| 0x40020010 | DMA1_S0CR | EN, interrupt enables, DIR, MINC, CIRC, priority and TRBUFF. |
| 0x40020014 | DMA1_S0NDTR | 16-bit count. Reads show remaining bytes. |
| 0x40020018 | DMA1_S0PAR | RDR source or TDR destination. |
| 0x4002001C | DMA1_S0M0AR | Programmed memory base. Incrementing the working pointer leaves this register unchanged. |
| 0x40020024 | DMA1_S0FCR | Direct mode. Reset value 0x21. FIFO threshold and interrupt enable read back. |

[Tables 98 and 118][mux] give the request and channel mappings. A disconnected
stream may be enabled. Reject two active routes to the same nonzero request and
reject a route inconsistent with PAR. EGE has no connected consumer (§§17.4.4 and 17.6.1).

A four-byte reception can start with request 45, PAR 0x40004824, M0AR 0x30000000,
NDTR 4 and CR 0x0010041D. This selects memory increment and interrupts on transfer
error, half transfer and completion. Set CIRC (bit 8) to reuse the same buffer.
D2 SRAM1 spans 16 KiB from 0x30000000 ([DS13313 Rev 5 §3.3.2][ds]). Both callbacks
must enforce the board's address map. A failed write must leave memory intact.

## Transfer boundaries

Flag names and masks below use stream 0 as an example.

- With the stream disabled, the request disconnected or the count at zero, the model
  declines the request and never calls the bus. Otherwise it acknowledges the source,
  attempts one destination write and decrements the count on success. MINC advances
  the memory pointer by one byte per successful transfer ([§§15.3.4, 15.3.9][dma]).
- Halfway sets HTIF0 (0x10). Completion sets TCIF0 (0x20). Normal mode clears EN.
  Circular mode reloads the programmed count and reuses the initial base. Software
  disabling the stream between requests sets TCIF0 and preserves the remaining count.
  Clear all flags before re-enabling. A fresh enable reloads the programmed count.
  Rewrite the count and base to resume at a different position
  ([§§15.3.10, 15.3.14–16, 15.3.19, 15.5.6][completion]).
- A failed destination write sets TEIF0 (0x08) and disables the stream. The request
  was already acknowledged on the peripheral side. The model keeps the pre-write
  count on failure. A failed TX read (`None`) likewise sets TEIF and disables
  the stream without writing TDR. Software should reprogram the stream for recovery. The proof
  makes no claim about the hardware's residual count on a fault.
- The external IRQ 11 level is the OR of enabled HTIF0, TCIF0 and TEIF0 flags.
  Status reads leave them set. Clearing one leaves any others asserted
  ([§§15.3.20, 15.4 and 15.5.1–10][flags], [Table 140][irq]).
- While enabled, NDTR, PAR, M0AR, PL, DIR and MINC are protected (§§15.5.5–8).
  A stop store can clear EN and TRBUFF while leaving PL, DIR and MINC intact. The model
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
incrementing ranges that wrap the 32-bit address space. The model excludes DMA2,
bus contention, bursts, FIFO mode, double buffering and cache coherence.
The caller drives serial line timing and peripheral errors separately.

## Checks

Run `cargo test --locked --test dma` for [register tests](../crates/plimsoll/tests/dma.rs).
They include three circular passes for every even count from 2 to 64 and all four
half/complete interrupt masks, plus an artificial bus covering the top of the
32-bit address space. Run `just prove-dma` for the [Kani harness](../proofs/dma.rs).
It checks a two-byte block with arbitrary data, nonwrapping bases, increment and
circular settings, write outcomes, interrupt masks and write-one-to-clear requests.
A second harness primes streams 0 and 1 with independent two-byte RX and TX buffers
and sticky half-transfer flags. It varies the winner, data, bus success and clear mask.
It checks callback addresses, RX contents and the losing stream’s registers and flags.
The [Embassy replay](../probes/embassy-usart/README.md) checks cancellation and restart.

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
