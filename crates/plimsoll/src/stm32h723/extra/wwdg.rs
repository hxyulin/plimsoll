//! RM0468 Rev 3 §§49.4–6. Assume normal supply conditions (ES0491 Rev 9 §2.16.1).

use super::RegisterError;

const WDGA: u32 = 1 << 7;
const EWI: u32 = 1 << 9;

/// Free-running system window watchdog at 0x5000_3000, driven by PCLK cycles.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Wwdg1 {
    cr: u32,
    cfr: u32,
    phase: u64,
    ewif: bool,
    reset: bool,
}

impl Default for Wwdg1 {
    fn default() -> Self {
        Self {
            cr: 0x7f,
            cfr: 0x7f,
            phase: 0,
            ewif: false,
            reset: false,
        }
    }
}

impl Wwdg1 {
    /// WWDG1 vector number in the NVIC.
    pub const IRQ: u8 = 0;

    /// Whether EWIF is set and the early wakeup interrupt is enabled.
    pub fn interrupt_pending(&self) -> bool {
        self.ewif && self.cfr & EWI != 0
    }

    /// Read CR, CFR or SR at its byte offset.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        match offset {
            0 => Ok(self.cr),
            4 => Ok(self.cfr),
            8 => Ok(u32::from(self.ewif)),
            _ => Err(RegisterError::Access),
        }
    }

    /// Read the low halfword of a register.
    pub fn read16(&self, offset: u32) -> Result<u16, RegisterError> {
        Ok(self.read32(offset)? as u16)
    }

    /// Write the low halfword with the same checks as [Self::write32].
    pub fn write16(&mut self, offset: u32, value: u16) -> Result<(), RegisterError> {
        self.write32(offset, value.into())
    }

    /// Load T, set WDGA or EWI, configure the divider and window, or write zero to clear EWIF.
    /// A window violation latches a reset until [Self::advance_pclk_cycles] observes it.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0 if value <= 0xff => {
                let early = self.cr & WDGA != 0 && (self.cr & 127) > (self.cfr & 127);
                self.cr = value | (self.cr & WDGA);
                self.reset |= early || self.cr & 0xc0 == WDGA;
            }
            4 if value & !0x3a7f == 0 => {
                self.cfr = value | (self.cfr & EWI);
                self.phase %= self.divider();
            }
            8 if value <= 1 => self.ewif &= value != 0,
            0 | 4 | 8 => return Err(RegisterError::Configuration),
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    fn divider(&self) -> u64 {
        4096 << (self.cfr >> 11)
    }

    /// Consume PCLK cycles up to the first reset. Return true once and restore defaults.
    /// Pass zero to poll for an immediate software or early-refresh reset.
    pub fn advance_pclk_cycles(&mut self, cycles: u64) -> bool {
        let divider = self.divider();
        self.phase += cycles % divider;
        let ticks = cycles / divider + self.phase / divider;
        self.phase %= divider;
        let t = u64::from(self.cr & 127);
        if self.reset || (self.cr & WDGA != 0 && ticks > t.saturating_sub(64)) {
            *self = Self::default();
            return true;
        }
        // Even with WDGA clear, T wraps modulo 128 and can reach the early warning.
        let until_warning = if t > 64 { t - 64 } else { t + 64 };
        self.ewif |= ticks >= until_warning;
        self.cr = (self.cr & WDGA) | ((t + 128 - ticks % 128) as u32 & 127);
        false
    }
}
