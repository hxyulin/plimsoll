# Buffered Embassy CAN on STM32H723

Run `KEEL=/path/to/keel just embassy-can` with [Keel][keel], the pinned Rust toolchain,
the thumbv7em-none-eabihf target, arm-none-eabi-objcopy and shasum. The [runner](run.sh)
builds the [guest](guest.rs) with locked embassy-stm32 0.6.0, release LTO, overflow checks
and one codegen unit. It prints the compiler version and both image digests.
This is a simulation image with host initialization and breakpoints. Never flash it.

## A first frame can wait indefinitely

**A passing replay requires a stalled receive during setup.** This is a confirmed simulation
result. The [host](driver.rs) also checks that a later frame releases both in arrival order.

1. Bind IT0 and IT1, call `CanConfigurator::new` and enter normal mode on FDCAN1.
2. After INIT clears, supply 11 idle bits and one complete standard frame, ID 0x50 with
   bytes 01 5A. Let IRQ 19 run before `buffered(tx, rx)` installs the channels.
3. Poll `reader.receive()` once. FIFO 0 still holds one frame. RF0N is clear, no interrupt
   is pending and the task has no wake. Without further events the receive stays pending.
4. Supply ID 0x50 with bytes 02 5A. The task receives 01 5A followed by 02 5A.

The [nonbuffered handler][handler] clears RF0N and wakes a waiter before one exists.
[Buffered setup][setup] switches the channel references without draining the FIFO.
RM0468 Rev 3 §§61.5.15, 27–28 separate new-message notification from FIFO acknowledgement.
The queued frame does not cause another new-message event by itself. This reproduces
a missed notification in the driver transition. It does not establish that a complete
frame fits inside this instruction window on a running board. Preemption or a delay between
the two public calls can extend the interval.

| rustc 1.100.1 | Flash bytes | Setup stalls / boundaries | RX handler boundaries with both delivered |
|---|---:|---:|---:|
| s | 33,016 | 252 / 441 | 946 |
| 3 | 37,730 | 211 / 388 | 817 |

Each setup continuation starts from a clone after one instruction from the INIT clear
through the instruction before the ready marker. A separate sweep starts with the reader
pending and frame one queued. It delivers frame two at each instruction boundary from
before interrupt entry through return. These counts apply only to the measured builds.

## Traffic and backpressure

- Cancel a pending receive. Queue eleven frames in decreasing ID order, filling the three
  hardware slots and eight channel slots. Drop the pending twelfth write and poll write 13.
  An incoming ID 0x50 wins arbitration. The first local completion lets the writer resume.
  Require local payloads 1–11 and 13 exactly once, empty hardware and a fresh receive.
- Repeat with 32 nominal bit-zero errors after losing arbitration. Embassy handles BO with
  automatic recovery disabled. The host clears INIT without setting CCE. After 1,419
  recessive samples the transmitter still waits one bit. The same sequence must then drain.
  This tests queue preservation under a supervisor that releases INIT. Fleet's separate
  queue-purge policy and recovery handler are outside this replay.
- Withhold interrupts for four arrivals. The hardware retains the first three and sets RF0L.
  After the handler drains them, the host clears RF0L. Keep the reader suspended while
  delivering 14 more frames with IRQ service. The [buffered handler][handler] acknowledges
  frame 17 and ignores the failed channel send. The reader gets frames 1–16, then 18 after
  it resumes. This software drop leaves RF0L clear. No lost-message error reaches the reader.
- In a separate boot, use `buffered_fd` to echo a 64-byte standard frame with BRS. Compare
  the ID, both format flags and all bytes. Data timing is 16 quanta at 80 MHz.

## Execution assumptions

The [linker script](probe.ld) puts vectors at 0x08000000. Keel starts with VTOR there,
MSP at 0x20008000, initialized data copied into DTCM and BSS zeroed. The host splits
doubleword RAM transfers into adjacent words. As in the [USART probe][uart], only selected
startup registers are backed. Oscillator and PLL ready bits settle between accesses.
The guest selects a 24 MHz HSE and PLL2Q at 80 MHz for CAN, leaving the CPU on HSI.
The host checks the CAN clock selector and gate, PD0/PD1 AF9 (DS13313 Rev 5 Table 8),
nominal timing for 1 Mbit/s, interrupt enables and the [device effects][model].

One task polls on entry and after a wake. The host allows 65,536 steps per setup or
marker interval and 16,384 per interrupt drain or handler sweep. Unexpected breakpoints,
unsupported instructions, missing wakes outside the recorded case and exhausted budgets
fail. Interrupt delivery is immediate when eligible unless explicitly withheld.
There is no executor timing, Embassy time driver, delay compensation, transceiver model,
physical bus capture or validation of the board clock tree.

[keel]: https://github.com/hxyulin/keel/commit/da95381ee16403b2b10bb2787740375a3606d0e2
[handler]: https://docs.rs/crate/embassy-stm32/0.6.0/source/src/can/fdcan.rs#643
[setup]: https://docs.rs/crate/embassy-stm32/0.6.0/source/src/can/fdcan.rs#449
[model]: ../../docs/fdcan.md
[uart]: ../embassy-usart/README.md
