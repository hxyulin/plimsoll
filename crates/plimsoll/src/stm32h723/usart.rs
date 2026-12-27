//! USART asynchronous transmit timing, RM0468 Rev 3 §§53.5.20 and 53.8.1–4, 13.

use super::RegisterError;

const UE: u32 = 1;
const TE: u32 = 1 << 3;
const OVER8: u32 = 1 << 15;
const DEM: u32 = 1 << 14;
const DEP: u32 = 1 << 15;

// Bit periods remaining after the current one. Lead time and stop both idle high.
pub(super) fn frame_high(byte: u8, remaining: u32, bit_samples: u32) -> bool {
    match (remaining - 1) / bit_samples {
        9 => false,
        bit @ 1..=8 => byte & (1 << (8 - bit)) != 0,
        _ => true,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Idle,
    Sending {
        byte: u8,
        remaining: u32,
    },
    Releasing {
        remaining: u32,
    },
}

/// One 8N1 USART transmitter with optional RS485 driver enable.
///
/// Advance in sample periods, starting after transmitter startup. The caller supplies
/// the sample clock and maps TX and DE onto external pins.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UsartTx {
    cr1: u32,
    cr3: u32,
    phase: Phase,
    queued: Option<u8>,
}

impl UsartTx {
    /// Read CR1 or CR3 at its port-relative byte offset.
    ///
    /// # Errors
    ///
    /// Returns [`RegisterError::Access`] for any other offset.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        match offset {
            0 => Ok(self.cr1),
            8 => Ok(self.cr3),
            _ => Err(RegisterError::Access),
        }
    }

    /// Configure CR1 and CR3 or submit an octet via TDR. Disable UE before reconfiguring.
    ///
    /// # Errors
    ///
    /// Unsupported formats, live configuration changes and writes to a disabled or full
    /// transmitter are rejected before changing state.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0 if value & !(UE | TE | OVER8 | (0x3ff << 16)) != 0 => {
                return Err(RegisterError::Configuration);
            }
            0 => {
                if self.cr1 & UE != 0
                    && ((self.cr1 ^ value) & !UE != 0
                        || (self.phase != Phase::Idle && value & UE == 0))
                {
                    return Err(RegisterError::State);
                }
                self.cr1 = value;
            }
            8 if value & !(DEM | DEP) != 0 => return Err(RegisterError::Configuration),
            8 if self.cr1 & UE != 0 => return Err(RegisterError::State),
            8 => self.cr3 = value,
            0x28 => {
                let byte = u8::try_from(value).map_err(|_| RegisterError::Configuration)?;
                if !self.enabled() || self.queued.is_some() {
                    return Err(RegisterError::State);
                }
                if self.phase == Phase::Idle {
                    self.phase = self.send(byte, self.guard(21));
                } else {
                    self.queued = Some(byte);
                }
            }
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    fn enabled(&self) -> bool {
        self.cr1 & (UE | TE) == UE | TE
    }

    fn guard(&self, shift: u32) -> u32 {
        if self.cr3 & DEM != 0 {
            self.cr1 >> shift & 31
        } else {
            0
        }
    }

    fn bit_samples(&self) -> u32 {
        if self.cr1 & OVER8 != 0 { 8 } else { 16 }
    }

    fn send(&self, byte: u8, lead: u32) -> Phase {
        Phase::Sending {
            byte,
            remaining: lead + 10 * self.bit_samples(),
        }
    }

    /// Level at the TX signal, or `None` if the transmitter is disabled.
    pub fn tx_high(&self) -> Option<bool> {
        if !self.enabled() {
            return None;
        }
        let Phase::Sending { byte, remaining } = self.phase else {
            return Some(true);
        };
        Some(frame_high(byte, remaining, self.bit_samples()))
    }

    /// Level at the DE signal, or `None` if the driver-enable function is disabled.
    pub fn de_high(&self) -> Option<bool> {
        (self.enabled() && self.cr3 & DEM != 0)
            .then_some((self.phase != Phase::Idle) ^ (self.cr3 & DEP != 0))
    }

    /// Consume sample periods, crossing at most two characters and their guards.
    pub fn advance_samples(&mut self, mut samples: u32) {
        while samples > 0 {
            let remaining = match &mut self.phase {
                Phase::Idle => return,
                Phase::Sending { remaining, .. } | Phase::Releasing { remaining } => remaining,
            };
            if samples < *remaining {
                *remaining -= samples;
                return;
            }
            samples -= *remaining;
            let tail = self.guard(16);
            self.phase = match (self.phase, self.queued.take()) {
                // A write in DEDT must wait for the current tail and another DEAT.
                (Phase::Releasing { .. }, Some(byte)) => self.send(byte, self.guard(21)),
                (Phase::Sending { .. }, Some(byte)) => self.send(byte, 0),
                (Phase::Sending { .. }, None) if tail != 0 => Phase::Releasing { remaining: tail },
                _ => Phase::Idle,
            };
        }
    }
}
