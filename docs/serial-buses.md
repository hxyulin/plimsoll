# STM32H723 serial buses

The controllers use peripheral-relative byte offsets. Use aligned `read32` and `write32`
for the registers below and byte access for the indicated data ports. A rejected access
returns `RegisterError` before changing controller or peer state. The caller supplies clock
gating, reset, device selection and pin routing. No register access advances a kernel clock.

| Controller | Word offsets | Byte offsets |
|---|---|---|
| [Spi](../crates/plimsoll/src/stm32h723/spi.rs) | CR1 0x00, CR2 0x04, CFG1 0x08, CFG2 0x0c, IER 0x10, SR 0x14, IFCR 0x18 | TXDR 0x20, RXDR 0x30 |
| [I2c](../crates/plimsoll/src/stm32h723/i2c.rs) | CR1 0x00, CR2 0x04, TIMINGR 0x10, ISR 0x18, ICR 0x1c, RXDR 0x24, TXDR 0x28 | RXDR 0x24, TXDR 0x28 |
| [OctoSpi](../crates/plimsoll/src/stm32h723/octospi.rs) | CR 0x00, DCR1–4 0x08–0x14, SR 0x20, FCR 0x24, DLR 0x40, AR 0x48, CCR 0x100, TCR 0x108, IR 0x110, ABR 0x120 | DR 0x50 |

## SPI

Pass a stateful MOSI-to-MISO byte function to `Spi::new`. Configure MASTER and retain
DSIZE = CRCSIZE = 7. Set SPE to preload TXDR, then set CSTART. Each frame consumes
eight serial periods of 2 through 256 kernel clocks. Call `advance_kernel_clocks` with
any batch size. The peer sees each complete frame once. Disabling flushes both FIFOs.
The model counts a shifting byte against the 16-byte transmit capacity until it finishes.

TSIZE zero selects continuous operation. A finite transfer sets TXTF on the last enqueue,
then EOT and TXC on completion. Simplex TX-only mode (`CFG2.COMM = 01`) transmits without
filling RXDR or setting OVR. In multi-master mode (`CFG2.SSOE = 0`), driving the selected
SS input to its active level (`SSIOP`) — via `CR1.SSI` when `SSM = 1`, or `set_nss_low`
when `SSM = 0` — immediately triggers a mode fault (`MODF`) even while `SPE = 0`, clearing
`SPE`, `CSTART`, `MASTER` and both FIFOs (§55.4.12, verified on STM32H723VG Rev Z).
Setting `CFG2.SSOE = 1` selects single-master mode and disables `MODF` detection even when
`SSM = 1`. IFCR clears latched flags.
RXP and TXP follow FTHLV. See [RM0468 Rev 3 §§55.11–12][spi]. The byte boundary excludes
clock edges, inter-frame delays, DMA, CRC and transfer extensions. [ES0491 Rev 9 §2.21.3][errata]
allows a TXP interrupt with SPE clear. Clock-ratio stalls and output truncation are excluded.

The [SPI tests](../crates/plimsoll/tests/spi.rs) cover every MBR setting, partial frames,
FIFO limits, overrun and finite transfers. They replace the LCD and sensor fixtures with
a recording peer or a byte transformation.

## I2C v2

Pass an `I2cTarget` to `I2c::new`. A START invokes `start` with the seven-bit address and
direction. The target acknowledges the address and each TXDR byte separately. A NACK
ends the transaction and latches NACKF and STOPF. Write their respective ICR bits to
clear them. RXDR reads fetch target bytes synchronously. The last byte service produces
TCR for RELOAD, STOP for AUTOEND, or TC for software end, in that order.
At TCR write a nonzero count with the same address and direction. At TC a new START
can address another target or switch direction without a STOP.

See [RM0468 Rev 3 §§52.4, 52.6–7][i2c]. TXE stays set between accesses. Disabling resets
the controller state without synthesizing a target byte or STOP. TIMINGR and filters are
stored. `inject_bus_error`, `inject_arbitration_lost`, `set_bus_busy` and
`set_clock_stretch` model discrete bus faults (`ISR.BERR`, `ISR.ARLO`, `ERRIE`, stuck
`BUSY`, and withheld `TXIS`/`RXNE`/`TC`/`TCR` during SCL stretching). The model excludes
analog rise/fall timing, slave operation, ten-bit addressing, SMBus, DMA and
[ES0491 Rev 9 §2.18][errata] electrical timing faults.
The [I2C tests](../crates/plimsoll/tests/i2c.rs) exercise all address encodings, both NACK
sites, zero and 255-byte blocks and a write followed by repeated START and read.

## OCTOSPI

Use `OctoSpi::default()` and configure DEVSIZE before addressed commands. An address
phase selects AR as the trigger for reads and commands without data. Otherwise use IR.
A write with data starts on the first DR byte. This permits staging a read in write mode
before changing FMODE. ABR never starts communication. See
[RM0468 Rev 3 §25.4.8][indirect] and [§§25.7.1–10, 14–17][ospi].

Inspect `pending()` for the instruction, address, alternate bytes, line counts and dummy
cycles. For a read, call `supply_read` once with exactly DLR + 1 bytes. Supply kernel
clocks with `advance_kernel_clocks`. Each single or quad SDR phase takes its bit count
divided by its line count in serial periods. Multiply the total including dummy cycles
by PRESCALER + 1. The model pauses at byte boundaries for a missing reply, full receive
FIFO or empty transmit FIFO. It discards clocks spent waiting.

Drain `take_completed()` to observe completed commands in order, including the actual
transmitted bytes. TCF latches at wire completion. BUSY includes unread FIFO data.
The peer owns flash timing, address interpretation and persistence. Out-of-range accesses
are diagnosed before starting. The model excludes undefined lengths, automatic splitting,
polling, memory mapping, DTR, DQS, HyperBus, pin timing and the faults in
[ES0491 Rev 9 §2.8][errata]. CSHT, delay controls and MAXTRAN have no timing effect here.
The [OCTOSPI tests](../crates/plimsoll/tests/octospi.rs) check a mixed-width read at the
device limit, full FIFO stalls, split rejection, a quad instruction and a command-only write.

Run `cargo test --locked -p plimsoll --test spi --test i2c --test octospi`. These checks
cover register transactions. They make no guest replay or board timing claim.

[spi]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2255
[i2c]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=2041
[indirect]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=925
[ospi]: https://www.st.com/resource/en/reference_manual/dm00603761.pdf#page=937
[errata]:
  https://www.st.com/resource/en/errata_sheet/es0491-stm32h72xx73xx-device-errata-stmicroelectronics.pdf
