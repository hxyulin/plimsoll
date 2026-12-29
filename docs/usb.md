# STM32H723 OTG_HS device

[UsbOtgHs](../crates/plimsoll/src/stm32h723/usb.rs) models programmed I/O on the internal
full-speed PHY. Start with `UsbOtgHs::default()`. Use aligned 32-bit peripheral-relative
offsets. See [RM0468 Rev 3 §§62.14 and 62.15.6][rm]. [ES0491 Rev 9 §2.23.1][errata]
applies to host mode. The model excludes host operation, DMA, high speed, isochronous
traffic, battery charging, electrical timing and OTG negotiation.

## Reset and host input

Core reset via GRSTCTL.CSRST and FIFO flushes finish synchronously. Flushing a TX FIFO
(`GRSTCTL.TXFFLSH` without `CSRST`) while any bound IN endpoint still has `EPENA = 1`
returns `RegisterError::State` atomically per §§62.14.5 and 62.15.6; software must set
`SNAK` (latching `DIEPINT.INEPNE`) and `EPDIS` first. Global OUT NAK (`DCTL.SGONAK` /
`CGONAK`) latches and clears `GINTSTS.GOUTNAKEFF` and gates non-SETUP OUT delivery during
RM0468 §62.15.6 OUT endpoint teardown. Core reset retains GCCFG, DSPD,
SDIS and the two clock gate selections per §62.14.5. Unspecified GCCFG status bits read
as zero. GOTGINT stays clear in the absence of OTG negotiation. The host does not supply
descriptors or choose the device address.

1. Select GUSBCFG.FDMOD and PHYSEL. Set GCCFG.PWRDWN and DCFG.DSPD = 3.
   Use the B-session override or enable VBUS detection with host power present.
   Ungate the clocks and clear DCTL.SDIS.
2. Call `bus_reset()`. This input combines reset and speed detection. It clears the
   address, discards outstanding packets, places endpoints in NAK and latches USBRST
   and ENUMDNE. Acknowledge each by writing one to GINTSTS.
3. Program DOEPTSIZ0.STUPCNT before `deliver_setup([u8; 8])`. SETUP cancels a pending
   EP0 IN and clears stalls. Use `device_address()` and `soft_disconnected()` to observe
   guest actions. The host supplies requests and checks replies independently.
4. Use `advance_us` to supply frame time. The frame number wraps after 2048 frames.
   Calling `set_sof(false)` starts a silence interval. After 3000 µs the device suspends.
   Resuming frames wakes a suspended device.

## Packets and interrupts

| Offsets | Behavior |
|---|---|
| 0x00–0x28, 0x38, 0x3c, 0x104–0x120 | Global controls, reset, events, receive status, FIFO sizing and ID |
| 0x800–0x808, 0x810–0x81c, 0x834 | Device state, endpoint summaries and masks |
| 0x900 + 32n, 0xb00 + 32n | IN and OUT control for endpoints 0–8. Add 8 for flags and 16 for size. Add 24 for IN free words. |
| 0xe00 | PCGCCTL clock gates |
| 0x1000 + 0x1000n | IN data words for endpoint n. Read shared OUT payloads at 0x1000. |

EP0 supports single-packet control transfers up to its programmed MPS. Bulk and interrupt
endpoints support multi-packet transfers (`PKTCNT >= 1`, `XFRSIZ <= PKTCNT * MPS`),
terminating OUT transfers early on a short packet or zero-length packet and latching IN
`XFRC` on the final acknowledged packet. Program packet size, transfer size, EPENA and
CNAK for each data transfer. EP0 accepts a zero-length OUT status stage without a data
buffer. FIFO capacities are in words. The model keeps separate queues and assumes software
assigns nonoverlapping RAM regions.

`deliver_out` and `deliver_setup` enqueue a status, little-endian payload words and a
completion status. GRXSTSR peeks. GRXSTSP pops. Drain the reported payload rounded up to
words before popping again. Only popping completion raises XFRC or STUP. A short OUT
leaves the residual byte count visible. An invalid token leaves the device unchanged.

`take_in` includes the host ACK. A missing packet returns `None`. A zero-length reply
returns an empty vector. Only the ACK consumes the packet and latches XFRC. TXFE follows
GAHBCFG.TXFELVL, with half-empty and completely empty thresholds. Writing one to TXFE
cannot clear it. DIEPEMPMSK gates this level separately from DIEPMSK.

`irq_asserted()` combines endpoint flags and masks, DAINTMSK, global status and GINTMSK
with GAHBCFG.GINT. Clear endpoint events in DIEPINT or DOEPINT. Clearing GINTSTS leaves
the derived interrupt levels intact.

Run `cargo test --locked -p plimsoll --test usb` for the [register tests][tests]. They
cover reset values, FIFO boundaries, partial words, interrupt ordering, control and
non-control endpoints, disconnect, suspend and resume. They exclude firmware enumeration
policy and hardware timing.

[tests]: ../crates/plimsoll/tests/usb.rs
[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2667
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
