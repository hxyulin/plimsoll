//! STM32H723 RM0468 Rev 3 §§52.4, 52.6–7. See ES0491 Rev 9 §2.18.

use super::RegisterError;
use RegisterError::{Access, Configuration, State};

const READ: u32 = 1 << 10;
const START: u32 = 1 << 13;
const STOP: u32 = 1 << 14;
const RELOAD: u32 = 1 << 24;
const AUTOEND: u32 = 1 << 25;

const TXIS: u32 = 2;
const RXNE: u32 = 4;
const NACKF: u32 = 16;
const STOPF: u32 = 32;
const TC: u32 = 64;
const TCR: u32 = 128;
const BERR: u32 = 1 << 8;
const ARLO: u32 = 1 << 9;
const BUSY: u32 = 1 << 15;
const ERRIE: u32 = 1 << 7;

/// Target-side events on a seven-bit bus. An implementation may route multiple addresses.
pub trait I2cTarget {
    /// Address phase, including repeated START. Return true for ACK.
    fn start(&mut self, address: u8, read: bool) -> bool;
    /// Accept a byte sent by the master. Return true for ACK.
    fn write(&mut self, byte: u8) -> bool;
    /// Supply one byte to the master.
    fn read(&mut self) -> u8;
    /// Observe a generated STOP, including after a NACK.
    fn stop(&mut self);
}

/// I2C v2 master with synchronous target responses and discrete bus fault injection.
///
/// TIMINGR and filters are stored. Byte service is atomic and excludes analog rise/fall
/// waveforms and the timing faults in ES0491 Rev 9 §2.18.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct I2c<T> {
    target: T,
    cr1: u32,
    cr2: u32,
    timing: u32,
    flags: u32,
    remaining: u8,
    bus_busy: bool,
    clock_stretched: bool,
}

impl<T: I2cTarget> I2c<T> {
    /// Attach an explicit target to a disabled, reset master.
    pub fn new(target: T) -> Self {
        Self {
            target,
            cr1: 0,
            cr2: 0,
            timing: 0,
            flags: 0,
            remaining: 0,
            bus_busy: false,
            clock_stretched: false,
        }
    }

    /// Inject a misplaced START/STOP bus error (`ISR.BERR`, RM0468 §52.7.7).
    pub fn inject_bus_error(&mut self) {
        if self.cr1 & 1 != 0 {
            self.flags |= BERR;
            if self.flags & BUSY != 0 {
                self.target.stop();
                self.flags &= !(BUSY | TXIS | RXNE | TC | TCR);
                self.remaining = 0;
            }
        }
    }

    /// Inject an arbitration loss (`ISR.ARLO`, RM0468 §52.7.7), releasing an active transfer.
    pub fn inject_arbitration_lost(&mut self) {
        if self.cr1 & 1 != 0 {
            self.flags |= ARLO;
            if self.flags & BUSY != 0 {
                self.target.stop();
                self.flags &= !(BUSY | TXIS | RXNE | TC | TCR);
                self.remaining = 0;
            }
        }
    }

    /// Hold the external bus busy (e.g. a wedged target holding SDA low across MCU reset).
    pub fn set_bus_busy(&mut self, busy: bool) {
        self.bus_busy = busy;
    }

    /// Hold SCL stretched low by the target, withholding `TXIS`/`RXNE`/`TC`/`TCR` until released.
    pub fn set_clock_stretch(&mut self, stretched: bool) {
        self.clock_stretched = stretched;
    }

    fn effective_flags(&self) -> u32 {
        let mut f = self.flags;
        if self.bus_busy {
            f |= BUSY;
        }
        if self.clock_stretched {
            f &= !(TXIS | RXNE | TC | TCR);
        }
        f
    }

    /// Inspect the target without generating a bus event.
    pub fn target(&self) -> &T {
        &self.target
    }

    /// Supply external changes between bus events.
    pub fn target_mut(&mut self) -> &mut T {
        &mut self.target
    }

    /// Whether an event interrupt (`I2C1_EV`, IRQ 31) is pending (`TXIS`/`RXNE`/`NACKF`/`STOPF`/`TC`/`TCR`).
    pub fn event_interrupt_pending(&self) -> bool {
        let f = self.effective_flags();
        f & self.cr1 & (TXIS | RXNE | NACKF | STOPF | TC) != 0 || f & TCR != 0 && self.cr1 & TC != 0
    }

    /// Whether an error interrupt (`I2C1_ER`, IRQ 32) is pending (`BERR`/`ARLO` gated by `ERRIE`).
    pub fn error_interrupt_pending(&self) -> bool {
        self.effective_flags() & (BERR | ARLO) != 0 && self.cr1 & ERRIE != 0
    }

    /// Whether any modeled status flag has its interrupt enabled (TCIE gates TC/TCR, ERRIE gates BERR/ARLO).
    pub fn interrupt_pending(&self) -> bool {
        self.event_interrupt_pending() || self.error_interrupt_pending()
    }

    /// Read a word. Reading RXDR consumes one byte.
    ///
    /// # Errors
    /// Rejects unknown offsets, wrong directions and empty RXDR reads.
    pub fn read32(&mut self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.cr1,
            4 => self.cr2,
            0x10 => self.timing,
            0x18 => self.effective_flags() | 1, // TXE between synchronous writes
            0x1c => 0,
            0x24 => self.read8(offset)?.into(),
            _ => return Err(Access),
        })
    }

    /// Write a word. START addresses the target immediately. STOP ends the bus transaction.
    ///
    /// # Errors
    /// Rejects unsupported modes and offsets, live timing changes and illegal bus transitions.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0 if value & !0x1ff7 != 0 => return Err(Configuration),
            0 => {
                if self.cr1 & 1 != 0 && (value ^ self.cr1) & 0x1f00 != 0 {
                    return Err(State);
                }
                self.cr1 = value;
                if value & 1 == 0 {
                    self.flags = 0;
                    self.remaining = 0;
                }
            }
            4 => self.command(value)?,
            0x10 if self.cr1 & 1 != 0 => return Err(State),
            0x10 if value & 0x0f00_0000 == 0 => self.timing = value,
            0x18 if value & !1 == 0 => {} // TXE flush, no buffered transmit byte
            0x1c if value & !(STOPF | NACKF | BERR | ARLO) == 0 => self.flags &= !value,
            0x10 | 0x18 | 0x1c => return Err(Configuration),
            0x28 => self.write8(offset, u8::try_from(value).map_err(|_| Configuration)?)?,
            _ => return Err(Access),
        }
        Ok(())
    }

    fn command(&mut self, value: u32) -> Result<(), RegisterError> {
        let start = value & START != 0;
        let stop = value & STOP != 0;
        if value & !0x03ff_67ff != 0 || start && stop {
            return Err(Configuration);
        }
        let busy = self.flags & BUSY != 0;
        let count = (value >> 16) as u8;
        if self.cr1 & 1 == 0 {
            return Err(State);
        }
        if stop {
            if !busy {
                return Err(State);
            }
        } else if start {
            if self.bus_busy && !busy {
                self.cr2 = value & !(START | STOP);
                self.flags |= ARLO;
                return Ok(());
            }
            if busy && self.effective_flags() & TC == 0 {
                return Err(State);
            }
        } else if busy
            && (self.effective_flags() & TCR == 0
                || count == 0
                || (value ^ self.cr2) & (READ | 0xfe) != 0)
        {
            return Err(State);
        }
        self.cr2 = value & !(START | STOP);
        if stop {
            self.stop();
        } else if start || busy {
            self.remaining = count;
            if start
                && !self
                    .target
                    .start((value >> 1) as u8 & 127, value & READ != 0)
            {
                self.flags |= NACKF;
                self.stop();
            } else {
                self.update();
            }
        }
        Ok(())
    }

    /// Read one RXDR byte and service the end of the block if applicable.
    ///
    /// # Errors
    /// Requires offset 0x24 and RXNE.
    pub fn read8(&mut self, offset: u32) -> Result<u8, RegisterError> {
        if offset != 0x24 {
            return Err(Access);
        }
        if self.effective_flags() & RXNE == 0 {
            return Err(State);
        }
        let byte = self.target.read();
        self.remaining -= 1;
        self.update();
        Ok(byte)
    }

    /// Send one TXDR byte. A target NACK is observable in ISR.
    ///
    /// # Errors
    /// Requires offset 0x28 and TXIS.
    pub fn write8(&mut self, offset: u32, byte: u8) -> Result<(), RegisterError> {
        if offset != 0x28 {
            return Err(Access);
        }
        if self.effective_flags() & TXIS == 0 {
            return Err(State);
        }
        if self.target.write(byte) {
            self.remaining -= 1;
            self.update();
        } else {
            self.flags |= NACKF;
            self.stop();
        }
        Ok(())
    }

    fn stop(&mut self) {
        self.target.stop();
        self.flags = (self.flags & (NACKF | BERR | ARLO)) | STOPF;
        self.remaining = 0;
    }

    fn update(&mut self) {
        self.flags = (self.flags & (NACKF | STOPF | BERR | ARLO)) | BUSY;
        if self.remaining != 0 {
            self.flags |= if self.cr2 & READ == 0 { TXIS } else { RXNE };
        } else if self.cr2 & RELOAD != 0 {
            self.flags |= TCR;
        } else if self.cr2 & AUTOEND != 0 {
            self.stop();
        } else {
            self.flags |= TC;
        }
    }
}
