# STM32H723 USART3 reception

[Interrupts](../crates/plimsoll/src/stm32h723/interrupts.rs) connects the
[receiver](../crates/plimsoll/src/stm32h723/usart_rx.rs) to IRQ 39 and to
[DMA1 stream 0](dma.md) through DMAMUX1 request 45. These are separate interrupt
sources. DMA1 stream 0 uses IRQ 11. See [RM0468 Rev 3 Tables 7, 98 and 140][rm].

## Receiver contract

Use aligned little-endian words at base 0x40004800. RDR also accepts byte and halfword reads
at offset 0x24. Unsupported widths, addresses and configurations fail before mutation.
The port starts at reset with clocks supplied. The caller provides completed 8N1 frames
after receiver startup. The model assumes REACK has settled by the next observation.

| Offset | Register | Supported behavior in [RM0468 Rev 3 §53.8][registers] |
|---|---|---|
| 0x00 | CR1 | FIFOEN, RXFNEIE, IDLEIE, RE and UE. Enabling requires FIFO reception. Clearing UE discards the queued data and resets flags. |
| 0x04 | CR2 | One stop bit, no inversion or swapping. |
| 0x08 | CR3 | DMAR and EIE. DDRE, OVRDIS and ONEBIT stay clear. |
| 0x0C, 0x2C | BRR, PRESC | 16x oversampling with a divisor of 16 through 65535 and no prescaling. Configure while disabled (§53.5.7). |
| 0x1C | ISR | Read status without acknowledgement. RXFNE, RXFT, RXFF, IDLE, ORE, NE and FE drive the receive checks. |
| 0x20 | ICR | Write ones to clear the selected flags. Only bits 7 through 0 are accepted. Bit 5 clears TXFE and leaves RXFNE alone. |
| 0x24 | RDR | Remove the oldest character. An empty read returns a placeholder zero. Consumers must test RXFNE before interpreting data. |

Call `usart3_input` to supply a [line event][rx]. The model accepts these events.

- `Byte(b)` appends a good character. The FIFO holds 16 characters in addition to RDR.
  With RXFTCFG at reset, RXFT starts at two characters. The 17th sets RXFF. The 18th sets
  ORE and leaves the first 17 intact ([Table 418, §§53.5.4, 53.5.6 and 53.8.9][fifo]).
  RXFNEIE enables interrupts for RXFNE or ORE.
- `Idle` supplies an idle frame after data. Clearing IDLE requires another character before
  the next idle indication. IDLEIE gates the interrupt. Startup silence is outside this model.
- `FramingError` and `Noise` supply receive errors during DMA operation. With DDRE clear
  the model follows [§53.8.4][ddre]. The affected character raises the corresponding flag
  without requesting DMA. EIE enables interrupts on FE, NE and ORE. The FIFO description
  in §53.5.4 also discusses per-character error tags. Check the DDRE behavior on silicon
  before relying on the modeled error path. The model excludes tagged error data outside
  this DMA mode.

Call `service_usart3_dma` separately for each [DMA service opportunity][requests]. The receiver
keeps its oldest character until DMAR is set and a routed stream accepts the request.
Once DMA reads RDR, the character has left the receiver even if writing SRAM fails.
Delaying this call permits an overrun or a competing CPU read. The direct `usart3_rx`
injection point in the CMSIS probe bypasses the receiver.

[ES0491 Rev 9 §§2.5.1 and 2.19][errata] cover concurrent serial DMA, SPI slave transmission,
auto baud and one-bit sampling. The DMA model requires TRBUFF. The receiver uses fixed baud
and majority sampling. There is no measured latency, clock drift, physical sampling, pin
inversion, parity, break recognition, transmitter activity or cache model.

## Checks

Run `cargo test --locked --test usart_rx` for [literal register cases][tests]. Run
`just prove-usart-rx` for the [Kani harnesses][proof]. The first varies 19 input bytes,
fills the FIFO, overruns it, frees one slot and wraps the tail. The second cancels a
two-byte transfer before or after its first beat and varies both bytes and the initial
buffer. A late character must remain readable and the cancelled buffer must stay intact.
These bounded proofs cover the device implementation. The
[Embassy replay](../probes/embassy-usart/README.md) checks compiled driver behavior separately.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[registers]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2107
[rx]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2069
[fifo]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2127
[ddre]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2120
[requests]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2098
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
[tests]: ../crates/plimsoll/tests/usart_rx.rs
[proof]: ../proofs/usart_rx.rs
