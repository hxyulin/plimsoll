# STM32H723 FDCAN1 message transfer

Use [Fdcan1](../crates/plimsoll/src/stm32h723/fdcan_messages.rs) for register transactions
or [Interrupts](../crates/plimsoll/src/stm32h723/interrupts.rs) for NVIC delivery.
The controller starts clocked in INIT. Supply sampled nominal bits with `fdcan1_bits`,
one arbitration opportunity with `fdcan1_arbitrate`, or a failed attempt with
`fdcan1_tx_bit_error`. No instruction or register access advances bus time.

## Register contract

References below are to [RM0468 Rev 3][rm]. Table 7 maps FDCAN1 at 0x4000A000 and
message RAM at 0x4000AC00 through 0x4000D3FF. Both take aligned little-endian words.
RAM starts zeroed by assumption. The model gives one controller exclusive access.
Sections can overlap. An element outside RAM fails when accessed (§61.4.2, Figure 767).

| Offset | Contract | Section |
|---|---|---|
| 0x00, 0x04, 0x0C, 0x10, 0x18, 0x1C, 0x48 | CREL, ENDN, DBTP, TEST zero, CCCR, NBTP and TDCR. INIT and CCE protect layout and timing. INIT preserves requests. Entering CCE clears FIFO state, TXBRP and TXBTO. | 61.4.1, 61.5.1–7, 14 |
| 0x20, 0x24 | TSCC disabled or one tick per explicit nominal sample outside INIT. TSCV wraps at 16 bits and raises TSW. Writes reset TSCV. | 61.5.8–9, 15 |
| 0x40, 0x44 | ECR reads clear CEL. PSR reads consume LEC, DLEC and received FD indications. | 61.5.12–13 |
| 0x50–0x5C | IR flags latch independently of IE. Write ones to clear. ILS routes enabled bits to line 0 or 1. ILE gates each line, IRQ 19 or 21. | 61.5.15–18, Table 140 |
| 0x80–0x88 | SIDFC standard filters in list order, range, dual or mask, reject or select FIFO. GFC routes nonmatches with ANMF. XIDFC stores layout only. | 61.4.2, 21, 61.5.19–21 |
| 0xA0–0xBC | Two blocking FIFOs, 0–64 slots each. RXESC selects the stride. RXFnA releases the occupied prefix ending at the index, including wrap. RXBC stores layout only. | 61.4.2–3, 18, 61.5.26–33 |
| 0xC0–0xD0, 0xD8, 0xE0, 0xF0 | TXBC configures up to 32 FIFO slots. TXESC sets the stride. TXFQS gives free space and indices. TXBAR adds consecutive requests from the put index, ignoring pending and unallocated bits. TXEFC stores layout only. | 61.4.2, 19, 61.5.34–38, 40, 42, 44 |

A stored frame sets RF0N or RF1N. Reaching the watermark or capacity raises the
corresponding flag. An arrival at a full or zero-size FIFO sets RF0L or RF1L without
overwriting older data. The status copy clears with IR. Clearing a new-message flag
does not acknowledge a slot. Occupied slots alone do not reassert it (§§61.5.15, 27–32).

## Bus boundaries and errors

Only the oldest pending request competes. A lower standard identifier wins. Supply an
optional competing frame and assume a peer acknowledges the winner. A local loss receives
the winner, keeps TXBRP set and leaves TEC alone. Reoffer any losing external frame
explicitly. A successful local attempt returns the transmitted frame, advances the FIFO,
clears TXBRP and sets TXBTO until reuse. TXBTIE gates TC for that slot. Draining the FIFO
also raises TFE (§§61.4.1–2, 61.5.15, 37–42). Equal IDs are outside the contract.

Classic frames carry up to eight bytes. FDOE enables FD. BRSE gates outgoing switching.
DLC 9–15 uses Table 503. The model follows the configured element sizes in §§61.4.18–19
and 61.5.33, 36 and Table 507. It interprets the eight-byte padding and truncation
example on p. 2510 as applying to eight-byte fields. It assumes larger fields transfer up
to their configured capacity, pads short Tx storage with 0xCC and discards excess Rx bytes.
F0DS controls FIFO 0 and F1DS controls FIFO 1 by assumption. The descriptions in §61.5.33
swap the FIFO numbers. The current timestamp represents SOF for the atomic exchange.

`tx_bit_error` models a nominal dominant bit sampled recessive (§61.5.13): each failure
adds eight to TEC and one to CEL, advancing through warning (96), passive (128) and
bus-off (256). `tx_ack_error` models a missing ACK (LEC = 3, ISO 11898-1 §12.1.4.2): TEC
increments only while below Error-Passive (128) and never triggers bus-off, keeping TXBRP
pending. `rx_error(lec)` increments REC up to the Error-Passive ceiling (`RP = 1`, 128)
without bus-off; successful receptions clear RP or decrement REC. Successful transmission
subtracts one from nonzero TEC. IR records error status edges. CEL saturates at 255 and
raises ELO (§§61.5.12–15). `DBTP` rejects `DSJW > DTSEG2`, and `timestamp_valid_for_brs()`
flags the §61.5.8 conflict between `TSCC.TSS = 1` and `CCCR.BRSE = 1`. REC counts
completed idle groups during bus-off recovery.

Bus-off sets INIT. Clear INIT without setting CCE to preserve the retry. The existing
[recovery model](../crates/plimsoll/src/stm32h723/fdcan.rs) waits for 129 groups of
11 recessive bits and holds transmission one further bit (§61.5.13 and [AN004 §2][an]).
Reception during that extra bit is assumed possible. Initial integration needs one group.

The model excludes extended IDs, remote frames, overwrite mode, dedicated buffers,
Tx queue mode, Tx cancellation registers, Tx events, high priority filter actions,
receive errors, ESI, clock synchronization delays, electrical timing and delay compensation.
DBTP stores timing fields for inspection. No bitstream is serialized. No EFBI, DAR or mixed
Tx storage is enabled, excluding the conditions in [ES0491 Rev 9 §2.22][es].
Invalid FIFO gaps, acknowledgements, oversized layouts and reserved configuration bits
can return diagnostics even when hardware would ignore or clamp a value.

## Evidence

Run `cargo test --locked --test fdcan_messages` for the [literal cases][tests].
Run `just prove-fdcan` for the [Kani harnesses][proof]. One checks interrupted recovery.
The other checks INIT preservation and CCE reset for every consecutive initial prefix
of every FIFO size 1 through 32 at a fixed base. The [compiled replay][probe] checks
driver outcomes separately. No hardware capture was used.

[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[es]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
[an]:
  https://www.bosch-semiconductors.com/media/ip_modules/pdf_2/m_can/m_can_an004_v1-0_busoff_recovery_handling.pdf
[tests]: ../crates/plimsoll/tests/fdcan_messages.rs
[proof]: ../proofs/fdcan.rs
[probe]: ../probes/embassy-can/README.md
