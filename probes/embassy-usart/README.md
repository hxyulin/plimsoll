# Embassy USART3, UART5 and DMA replay

Run `KEEL=/path/to/keel just embassy-usart` from the repository root with the pinned
Rust toolchain, the `thumbv7em-none-eabihf` target, shasum and [Keel with MOV to PC][keel].
The [runner](run.sh) builds a [standalone Rust guest](guest.rs) from its locked dependencies
with LTO, overflow checks, one codegen unit and release optimization levels `s` and `3`.
The `duplex` feature selects the [full-duplex schedules](duplex.rs) in a separate image.
It prints the compiler version and the six image digests. This simulation image assumes host
initialization and contains test breakpoints. Never flash it.

**A passing replay reproduces known failures in embassy-stm32 0.6.0.** The [host](driver.rs)
checks the outcomes below, including the specific panic and stalled task. A change to any of
those behaviors warrants review. The driver and its interrupt handlers are unmodified.

## USART3 observations

- Strict register checking rejects the first write of status bits 27, 23 and 22 into
  USART_ICR. [Embassy copies ISR into ICR][clear]. TXFT, TXFE and REACK occupy positions
  reserved in ICR ([RM0468 Rev 3 §53.8.11][icr]). The remaining experiments explicitly
  assume the reserved writes have no effect. Only the probe adapter masks those bits.
- A framing error immediately after the [DMAR readback][arm] can leave
  `read_until_idle` pending. The [handler][irq] disables EIE and DMAR before the task
  registers its waker. Idle setup then clears the error. The pending task has no wake,
  the stream is enabled with four bytes remaining, and four subsequent good characters
  without a gap produce no transfer or interrupt. Moving the error to just before the
  readback returns `Framing`. A future idle interrupt or external cancellation could
  still change the outcome.
- After 18 characters numbered 1 through 18 without DMA service, the task reports
  `Overrun`. Two software reads consume characters 1 and 2. With immediate DMA service
  on rearm, the next four-byte read returns 3 through 6 from the old queue. A reported
  overrun alone does not establish a new packet boundary.
- A failed destination write on the third beat sets TEIF0. [The DMA handler][dma] panics
  in exception 27. The replay requires breakpoint 255 there, the two-byte prefix intact
  and an untouched suffix. This stimulus is a memory bus failure, separate from serial input.
- Normal completion, completion before the first poll of the transfer, idle after one to
  three bytes, framing and noise after one byte, and cancellation after zero through four
  bytes all permit a clean next transfer. Cancellation also supplies a late character
  before rearming. The previous buffer and its guard bytes must stay unchanged.

- An idle gap that ends between the DMAR readback and the idle setup is cleared unseen. The
  first byte of one message and the first byte of the next come back as one two-byte read.

## UART5 DBUS

The same command builds the [receiver](receiver.rs) with the `dbus` feature and runs
[these schedules](dbus.rs). They use Fleet revision `85c8d83` as the reference for PD2 AF8,
100 kbaud 8E2 after the board inverter, and the gimbal receiver's 36-byte read and 18-byte
length check. A marker records each length decision or UART error. The host checks the
actual bytes. The guest omits parsing, logging, copying and the production executor.
The DMA buffer is in D2 SRAM1. Reception uses Fleet's DMA1 stream 5 with request 65
([RM0468 Rev 3 Tables 98 and 118][rm], [DS13313 Rev 5 Table 8][ds]).

**Both races reproduced with immediate IRQ delivery. Neither permanently stopped reception
with continuing periodic traffic.** Fork after each instruction from the DMAR store (offset
zero) through the first Pending marker. Repeat after one clean message. Each fork gets a
single bad first stop bit (`0x800`) or a complete packet followed by IDLE while the CPU is
paused. Startup allows 32,768 steps. Each subsequent wait for a marker allows 4,096 steps.

| rustc 1.100.1 | First read / rearm boundaries | FE missed | IDLE missed | Next PC at offset 0 / CR3 readback complete / ISR read complete |
|---|---:|---|---|---|
| `s` | 137 / 119 | 1–2 | 0–2 | 0x080014fa / 0x080014fe / 0x08001504 |
| `3` | 112 / 106 | 1 | 0–1 | 0x0800195e / 0x08001962 / 0x08001966 |

The [handler][irq] sees FE and disables DMAR and EIE. If the [task][arm] has already
read CR3 but has yet to read ISR, it uses the old DMAR value and clears FE during idle
setup. IDLEIE comes back on. No framing error reaches the caller. At offset zero the task
sees DMAR clear and reports Framing. After the ISR load it preserves FE for the first poll.
A missed IDLE needs only the ISR load to be outstanding.

- With no further good characters, the read stays pending. Silence alone did not rearm
  IDLE in the model. With 1–17 good bytes left in a damaged packet, the gap wakes the
  task with length zero. Two software RDR reads discard up to two bytes. Immediate DMA
  on rearm takes the remaining 0–15 bytes. With 1–2 bytes left the next good packet
  passes. With 3–17 left one more good packet fails the length check (19–33 bytes).
  The following packet passes.
- With an isolated FE followed by a full good packet, byte 18 overruns the FIFO.
  IDLE wakes the task with Overrun. Fifteen old bytes prefix the next packet. The
  receiver rejects 33 bytes and accepts the third good packet.
- With missed IDLE, DMA completes on byte 36. Both packets are rejected together.
  Rearming before the second gap also yields a zero-length read. Packet three passes.

These outcomes assume immediate DMA grants, including for queued bytes on rearm, and
the [FIFO error assumptions](../../docs/usart-rx.md) from §§53.5.4–6, 53.8.4 and 53.8.9.
The probe masks reserved ICR bits as in the USART3 replay.

**Timing.** A character takes 120 µs. A packet takes 2.16 ms every roughly 14 ms.
Assume one more character time for IDLE. That leaves about 11.72 ms to rearm before the
next start. The full merge schedule pauses the CPU for about 2.28 ms while DMA runs.
Even a final byte followed by IDLE needs about 120 µs after receipt. At Fleet's assumed
520 MHz that interval is 62,400 cycles. At the fixture's 64 MHz it is 7,680 cycles.
Neither fits an uninterrupted one- or two-instruction window at ordinary memory latency.
An already arriving bad character can finish at any phase during startup or late rearm.
For the FE stall, IRQ entry must also win the race with the ISR load. Keel supplies
instruction ordering only. There is no measurement of preemption, IRQ latency or incidence
on a board. Prompt rearm during regular quiet gaps avoids both schedules.

**Fleet-side mitigation.** Bound the read with an independent deadline and drop the future
on expiry. The guest uses a host deadline byte to exercise cancellation without a timer
driver. In a known quiet gap, after any queued bytes entered DMA, dropping and restarting
the read preserved the next packet in every failing schedule. This discards partial data.
A deadline based on the last good packet plus one period and a jitter margin needs a
measured margin. An arbitrary timeout can cut a packet and cannot restore lost data.

## Full duplex

One task holds a pending `flush()` and a pending four-byte DMA read on the two halves of a
split `Uart`. Two TX bytes are in flight and one RX byte has arrived.

- **Polling the read first can hang `flush()`.** The [interrupt handler][irq] disables TCIE and
  wakes both futures. The read's poll [copies ISR into ICR][poll], which clears TC. The flush
  then sees TC clear with its interrupt disabled. `read_until_idle` loses it when IDLE and TC
  arrive together. `read` loses it from TC alone. Polling `flush()` first completes both.
  [Embassy #7412][tc-fix] fixes this. In a control build that preserved TC and in one of
  upstream `81c866f`, both orders completed for both methods.
- Cancelling either future after any of the 321 TX sample positions and zero to four RX bytes
  lets the other finish. Both halves then complete a new transfer.
- The host also delivers TC, a byte, or a byte and an idle gap before each instruction of the
  cancelled read's cleanup, which is 240 boundaries at `s` and 230 at `3`. A byte lands either
  in the buffer before the transfer stops or in the FIFO. Dropping `flush()` runs no cleanup
  code, so that window is two boundaries.
- A cancelled `flush()` leaves TCIE set. The original transmission still wakes the task once.

The cancellation checks describe 0.6.0, which discards a byte that arrives between reads. Since
[Embassy #7430](https://github.com/embassy-rs/embassy/pull/7430) the next read returns it.

As a check on the cleanup sweep, a scratch copy of Embassy cleared TC only if it was set during
cleanup. The sweep failed and the other tests passed.

## Concurrent DMA write and read

The `tx-dma` image runs [UartTx::write](tx_dma.rs) on DMA1 stream 1 beside stream 0's
`read` or `read_until_idle`. The task polls both before the first grant. The second four-byte
SRAM slot holds TX data. Each guest stage has a 4,096-instruction limit.

- Either future can finish first. The idle case ends after two bytes. A separate four-byte
  case leaves IRQs 11 and 12 pending together and checks both handlers before resuming.
  A `flush()` immediately after the write waits for the last stop bit.
- Drop the write after zero through four grants. In separate copies offer one more grant before
  each cleanup instruction, including interrupt entry when pending. Across the five prefixes
  this covers 1,114 boundaries at `s` and 1,084 at `3` for each read method. Reuse the same
  source address immediately. Check every 8N1 sample for exactly the accepted prefix followed
  by the replacement message. The original read must still complete.
- With one RX byte received, grant two successful TX reads and fail the third. TEIF1 sets
  and the [DMA handler][dma] panics at breakpoint 255 in exception 28. Only the two accepted
  bytes transmit. The simulated bus error assumes the [atomic grant assumption](../../docs/dma.md).
  No new lost wakeup appeared in these schedules.

## Scheduling and memory

The task polls on entry and after a real interrupt wake. It yields a marker on Pending.
The host injects inputs at that boundary or between instructions. For the framing error
sweep, it clones CPU, memory and devices after every instruction from the DMAR enable
store through the first Pending marker, then injects exactly one error in each copy.
The control uses fixed-length `read`. Each copy must either report `Framing` or exhibit
the stalled state above. Unexpected panics, other errors and budget exhaustion fail.
The main trace allows 32,768 steps and each injected continuation allows 4,096.

| rustc 1.100.1 | Flash bytes | BSS bytes | Largest observed stack in bytes | Stalls / boundaries for `read_until_idle` | Stalls / boundaries for `read` |
|---|---:|---:|---:|---:|---:|
| `s` | 11,044 | 532 | 672 | 6 / 145 | 0 / 132 |
| `3` | 11,668 | 532 | 640 | 6 / 147 | 0 / 140 |

Both images stalled at offsets 2 through 7, counting the DMAR store as zero. These are
instruction boundaries for one compiled path. They provide neither time probabilities
nor a general stack bound. Stack use is the largest sampled displacement of MSP, including
exception frames. The linker reserves 16 KiB for the stack. DMA buffers occupy two separate
four-byte slots in a 17-byte SRAM1 fixture that also holds guard bytes and a scenario byte.

## Isolating the missed wakeup

In a separate control build of the same v4 USART driver, the only source change was to
pass `regs::Isr(sr.0 & (1 << 4))` instead of `sr` to `clear_interrupt_flags` in the
[idle setup block][arm]. This preserves a concurrent framing error for the first poll.
The host expected `Framing` after the DMAR check and required an empty list of stalls.
All 146 size-optimized and 148 speed-optimized injection points returned `Framing`.
The reserved-bit write at the earlier clear, overrun behavior and DMA panic remained.
This experiment isolates one race on the simulated device. It does not test other USART
versions or qualify a driver patch. The locked guest uses the original crate.

## Assumptions

The [linker script](probe.ld) places the initial stack pointer and handlers in flash at
0x08000000. Keel starts with VTOR there and zeroed DTCM. The guest runs Embassy initialization
and the public `UartRx::new` constructor. A startup fixture supplies a ready 64 MHz HSI,
settled power status, flash settings, no cache and clocked D2 SRAM1. Only listed startup
registers are backed. The fixture stores configuration and assumes ready signals settle
between accesses. It does not verify reset pulses, oscillator timing or the full clock tree
([RM0468 Rev 3 §§4.9, 6.8, 8.7, 12.4.26 and DBGMCU_CR][rm]).

The host checks PD9 and PD8 AF7 ([DS13313 Rev 5 Table 8][ds]), peripheral clocks, 1 Mbaud 8N1
configuration and memory effects. The [USART3 model](../../docs/usart-rx.md),
[DMA](../../docs/dma.md) and [NVIC](../../docs/nvic.md) use separate register models.
The run assumes immediate interrupt delivery when eligible and explicit DMA service.
It does not establish behavior for other USARTs, line formats, executors or silicon revisions.
No board capture was used.

[keel]: https://github.com/hxyulin/keel/commit/da95381ee16403b2b10bb2787740375a3606d0e2
[clear]: https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-stm32/src/usart/mod.rs#L2098-L2102
[arm]: https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-stm32/src/usart/mod.rs#L819-L881
[irq]: https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-stm32/src/usart/mod.rs#L41-L85
[poll]: https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-stm32/src/usart/mod.rs#L874-L881
[tc-fix]: https://github.com/embassy-rs/embassy/pull/7412
[dma]: https://github.com/embassy-rs/embassy/blob/84444a19eb57d978e3c09fcdc8e60cdd7278eb03/embassy-stm32/src/dma/dma_bdma.rs#L15-L38
[rm]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf
[icr]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2138
[ds]: https://www.st.com/resource/en/datasheet/stm32h723vg.pdf
