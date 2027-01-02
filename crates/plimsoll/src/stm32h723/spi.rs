//! STM32H723 RM0468 Rev 3 §§55.11.1–9 and 55.12. See ES0491 Rev 9 §2.21.

use super::RegisterError;
use RegisterError::{Access, Configuration, State};
use std::collections::VecDeque;

const SPE: u32 = 1;
const CSTART: u32 = 1 << 9;
const SSI: u32 = 1 << 12;
const COMM_TX_ONLY: u32 = 1 << 17;
const COMM_MASK: u32 = 3 << 17;
const MASTER: u32 = 1 << 22;
const SSM: u32 = 1 << 26;
const SSIOP: u32 = 1 << 28;
const SSOE: u32 = 1 << 29;
const EOT: u32 = 8;
const TXTF: u32 = 16;
const OVR: u32 = 64;
const MODF: u32 = 1 << 9;
const TXC: u32 = 1 << 12;
const DEPTH: usize = 16;

/// Full-featured SPI master with eight-bit full-duplex or simplex TX frames and
/// peripheral-relative offsets.
///
/// The peer exchanges logical bytes at frame completion. The caller owns chip select, pin
/// routing and the clock source. No CRC, DMA or system-clock races (ES0491 Rev 9 §2.21).
#[derive(Clone, Debug)]
pub struct Spi<P> {
    exchange: P,
    cr1: u32,
    size: u32,
    cfg1: u32,
    cfg2: u32,
    ier: u32,
    flags: u32,
    remaining: u32,
    phase: u32,
    nss_low: bool,
    tx: VecDeque<u8>,
    rx: VecDeque<u8>,
}

impl<P: FnMut(u8) -> u8> Spi<P> {
    /// Attach a peer to a reset controller. Each call receives MOSI and returns MISO.
    pub fn new(exchange: P) -> Self {
        Self {
            exchange,
            cr1: 0,
            size: 0,
            cfg1: 0x0007_0007,
            cfg2: 0,
            ier: 0,
            flags: 0,
            remaining: 0,
            phase: 0,
            nss_low: false,
            tx: VecDeque::new(),
            rx: VecDeque::new(),
        }
    }

    /// Drive the physical level of the external NSS input pin.
    /// An asserted hardware NSS triggers a mode fault in multi-master mode (SSOE = 0),
    /// even while SPE is clear (RM0468 Rev 3 §55.4.12; verified on STM32H723VG Rev Z).
    pub fn set_nss_low(&mut self, low: bool) {
        self.nss_low = low;
        if self.cfg2 & (SSM | MASTER) == MASTER && self.nss_active(self.cr1) {
            self.trigger_modf();
        }
    }

    // RM0468 Rev 3 §§55.4, 55.4.12, 55.11.1 and 55.11.4. SSOE = 1 selects single-master
    // mode and disables MODF detection even with SSM = 1 (verified on STM32H723VG Rev Z).
    fn nss_active(&self, cr1: u32) -> bool {
        if self.cfg2 & SSOE != 0 {
            return false;
        }
        let high = if self.cfg2 & SSM != 0 {
            cr1 & SSI != 0
        } else {
            !self.nss_low
        };
        high == (self.cfg2 & SSIOP != 0)
    }

    fn trigger_modf(&mut self) {
        self.flags |= MODF;
        self.cr1 &= !(SPE | CSTART);
        self.cfg2 &= !MASTER;
        self.tx.clear();
        self.rx.clear();
        self.phase = 0;
        self.remaining = 0;
    }

    fn status(&self) -> u32 {
        let threshold = ((self.cfg1 >> 5) & 15) as usize + 1;
        let txp = DEPTH - self.tx.len() >= threshold;
        let rxp = self.rx.len() >= threshold;
        let complete = if self.size == 0 {
            self.tx.is_empty()
        } else {
            self.flags & EOT != 0
        };
        self.flags
            | self.remaining << 16
            | u32::from(self.rx.len() >= 4) << 15
            | (self.rx.len() as u32 & 3) << 13
            | u32::from(complete) << 12
            | u32::from(txp && rxp) << 2
            | u32::from(txp) << 1
            | u32::from(rxp)
    }

    /// Test enabled interrupt sources, including TXP with SPE clear (ES0491 Rev 9 §2.21.3).
    pub fn interrupt_pending(&self) -> bool {
        let sr = self.status();
        sr & self.ier != 0 || sr & TXC != 0 && self.ier & EOT != 0
    }

    /// Read a control, configuration, interrupt enable or status word.
    ///
    /// # Errors
    /// Rejects unsupported offsets and data ports.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.cr1,
            4 => self.size,
            8 => self.cfg1,
            12 => self.cfg2,
            0x10 => self.ier,
            0x14 => self.status(),
            _ => return Err(Access),
        })
    }

    /// Write a configuration or control word. Disabling flushes both FIFOs.
    ///
    /// # Errors
    /// Requires master mode, byte frames, and a disabled controller for CR2 and CFG writes.
    /// Rejects reserved fields, unsupported modes and starts with SPE clear.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0 => {
                if value & !(SPE | CSTART | SSI) != 0 {
                    return Err(Configuration);
                }
                if value & SPE == 0 {
                    if value & CSTART != 0 && self.cr1 & CSTART == 0 {
                        return Err(State);
                    }
                    self.tx.clear();
                    self.rx.clear();
                    self.phase = 0;
                    self.remaining = 0;
                    self.cr1 = value & !CSTART;
                    if self.cfg2 & MASTER != 0 && self.nss_active(self.cr1) {
                        self.trigger_modf();
                    }
                } else if self.flags & MODF != 0 {
                    // RM0468 §55.4.12: SPE cannot be set while MODF remains latched.
                    self.cr1 = value & !(SPE | CSTART);
                    if self.cfg2 & MASTER != 0 && self.nss_active(self.cr1) {
                        self.trigger_modf();
                    }
                } else {
                    if self.cfg2 & MASTER == 0 {
                        return Err(Configuration);
                    }
                    if self.nss_active(value) {
                        self.cr1 = value;
                        self.trigger_modf();
                        return Ok(());
                    }
                    if self.cr1 & SPE == 0 || self.remaining == 0 && self.size != 0 {
                        if self.flags & EOT != 0 {
                            return Err(State);
                        }
                        self.remaining = self.size;
                    }
                    self.cr1 = value | (self.cr1 & CSTART);
                }
            }
            4 | 8 | 12 if self.cr1 & SPE != 0 => return Err(State),
            4 if value <= 0xffff => self.size = value,
            // RM0468 §55.11.3 & ES0491 Rev 9 §2.21.4: keep CRCSIZE at 7 (8-bit) while CRCEN
            // is clear; CRCSIZE < 7 with TSIZE > 0 corrupts the last received byte on silicon.
            8 if value & !0x7000_01e0 == 0x0007_0007 => self.cfg1 = value,
            12 if value & !0xf7c2_8000 == 0
                && value & MASTER != 0
                && matches!(value & COMM_MASK, 0 | COMM_TX_ONLY) =>
            {
                self.cfg2 = value;
                if self.nss_active(self.cr1) {
                    self.trigger_modf();
                }
            }
            0x10 if value & !0x7ff == 0 => self.ier = value,
            0x18 if value & !0xff8 == 0 => self.flags &= !value,
            4 | 8 | 12 | 0x10 | 0x18 => return Err(Configuration),
            _ => return Err(Access),
        }
        Ok(())
    }

    /// Queue one TXDR byte, optionally before CSTART (RM0468 §55.11.8).
    ///
    /// # Errors
    /// Requires offset 0x20, SPE and room in the FIFO and programmed transfer.
    pub fn write8(&mut self, offset: u32, value: u8) -> Result<(), RegisterError> {
        if offset != 0x20 {
            return Err(Access);
        }
        if self.cr1 & SPE == 0
            || self.tx.len() == DEPTH
            || self.size != 0 && self.tx.len() >= self.remaining as usize
        {
            return Err(State);
        }
        self.tx.push_back(value);
        if self.size != 0 && self.tx.len() == self.remaining as usize {
            self.flags |= TXTF;
            self.ier &= !6;
        }
        Ok(())
    }

    /// Consume the oldest RXDR byte (RM0468 §55.11.9).
    ///
    /// # Errors
    /// Requires offset 0x30 and a received frame.
    pub fn read8(&mut self, offset: u32) -> Result<u8, RegisterError> {
        if offset != 0x30 {
            return Err(Access);
        }
        self.rx.pop_front().ok_or(State)
    }

    /// Advance by kernel clocks before MBR division. Idle clocks cannot fund a later frame.
    pub fn advance_kernel_clocks(&mut self, mut clocks: u32) {
        let period = 16 << (self.cfg1 >> 28);
        while self.cr1 & CSTART != 0
            && let Some(&byte) = self.tx.front()
        {
            let needed = period - self.phase;
            if clocks < needed {
                self.phase += clocks;
                break;
            }
            clocks -= needed;
            self.phase = 0;
            self.tx.pop_front();
            let reply = (self.exchange)(byte);
            if self.cfg2 & COMM_MASK != COMM_TX_ONLY {
                if self.rx.len() == DEPTH {
                    self.flags |= OVR;
                } else {
                    self.rx.push_back(reply);
                }
            }
            if self.size != 0 {
                self.remaining -= 1;
                if self.remaining == 0 {
                    self.cr1 &= !CSTART;
                    self.flags |= EOT;
                }
            }
        }
    }
}
