//! RM0468 Rev 3 §§28.4.5–16, 28.4.23–25, 28.6 and 28.7.2.

use super::RegisterError;

const ADEN: u32 = 1;
const ADDIS: u32 = 2;
const ADSTART: u32 = 4;
const ADCALLIN: u32 = 1 << 16;
const ADVREGEN: u32 = 1 << 28;
const DEEPPWD: u32 = 1 << 29;
const ADCAL: u32 = 1 << 31;
const ADRDY: u32 = 1;
const EOSMP: u32 = 2;
const EOC: u32 = 4;
const EOS: u32 = 8;
const LDORDY: u32 = 1 << 12;

/// ADC1 single-ended software-triggered regular sequences of one to four ranks.
/// Use ADC1-relative offsets including 0x308 for the common CCR. Startup, disable
/// and calibration complete synchronously. Each conversion needs an explicit event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adc1 {
    samples: [u16; 20],
    isr: u32,
    ier: u32,
    cr: u32,
    cfgr: u32,
    smpr: [u32; 2],
    pcsel: u32,
    sqr1: u32,
    dr: u32,
    ccr: u32,
    rank: u32,
}

impl Default for Adc1 {
    fn default() -> Self {
        Self {
            samples: [0; 20],
            isr: 0,
            ier: 0,
            cr: DEEPPWD,
            cfgr: 1 << 31,
            smpr: [0; 2],
            pcsel: 0,
            sqr1: 0,
            dr: 0,
            ccr: 0,
            rank: 0,
        }
    }
}

impl Adc1 {
    /// Set the 16-bit input sampled at completion. Reject channels outside 0 through 19.
    pub fn set_channel(&mut self, channel: u8, raw: u16) -> Result<(), RegisterError> {
        *self
            .samples
            .get_mut(usize::from(channel))
            .ok_or(RegisterError::Configuration)? = raw;
        Ok(())
    }

    /// Whether any enabled status flag is set.
    pub fn interrupt_pending(&self) -> bool {
        self.ier & self.isr != 0
    }

    /// Read one aligned word. Reading DR clears EOC alone. Unknown offsets fail.
    pub fn read32(&mut self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.isr,
            4 => self.ier,
            8 => self.cr,
            0x0c => self.cfgr,
            0x10 | 0xc0 => 0,
            0x14 => self.smpr[0],
            0x18 => self.smpr[1],
            0x1c => self.pcsel,
            0x30 => self.sqr1,
            0x40 => {
                self.isr &= !EOC;
                self.dr
            }
            0x308 => self.ccr,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Write one aligned word. Reject unsupported fields and illegal sequencing
    /// before changing state. Configure the common clock while disabled and regular
    /// conversion fields while enabled and idle (§28.4.10).
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let mask = match offset {
            0 => LDORDY | 15,
            4 => 15,
            8 => ADEN | ADDIS | ADSTART | 0x300 | ADCALLIN | ADVREGEN | DEEPPWD | ADCAL,
            0x0c => 0x8000_001c,
            // RM0468 Rev 3 §§28.6.5, 28.6.25. Only unshifted, single-ended data.
            0x10 | 0xc0 => 0,
            0x14 | 0x18 => 0x3fff_ffff,
            0x1c => 0xfffff,
            0x30 => 0x1f7d_f7c3,
            0x308 => 0x003f_0000,
            _ => return Err(RegisterError::Access),
        };
        if value & !mask != 0 {
            return Err(RegisterError::Configuration);
        }
        match offset {
            0 => self.isr &= !(value & 15),
            8 => self.control(value)?,
            0x308 => {
                if self.cr & ADEN != 0 {
                    return Err(RegisterError::State);
                }
                if value >> 18 > 11 {
                    return Err(RegisterError::Configuration);
                }
                self.ccr = value;
            }
            0x10 if self.cr & ADSTART == 0 => {}
            0xc0 if self.cr & ADEN == 0 => {}
            0x10 | 0xc0 => return Err(RegisterError::State),
            _ if self.cr & (ADSTART | ADEN) != ADEN => return Err(RegisterError::State),
            4 => self.ier = value,
            0x0c if value & 0x1c == 16 => return Err(RegisterError::Configuration),
            0x0c => self.cfgr = value,
            0x14 => self.smpr[0] = value,
            0x18 => self.smpr[1] = value,
            0x1c => self.pcsel = value,
            0x30 => {
                if (0..4).any(|rank| channel(value, rank) >= 20) {
                    return Err(RegisterError::Configuration);
                }
                self.sqr1 = value;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn control(&mut self, value: u32) -> Result<(), RegisterError> {
        // ADCALLIN selects the calibration kind. The calibrated sample inputs already
        // represent ideal ADC results, and ADCAL clears synchronously.
        let mut config = value & (DEEPPWD | ADVREGEN | ADCALLIN | 0x300);
        if value & DEEPPWD != 0 {
            config &= !ADVREGEN;
        }
        if self.cr & ADSTART != 0 {
            return Err(RegisterError::State);
        }
        if self.cr & ADEN == 0 {
            if value & (ADDIS | ADSTART) != 0 || value & (ADCAL | ADEN) == (ADCAL | ADEN) {
                return Err(RegisterError::State);
            }
            if value & (ADCAL | ADEN) != 0 && (self.cr & config & ADVREGEN == 0) {
                return Err(RegisterError::State);
            }
            if value & ADEN != 0 {
                config |= ADEN;
                self.isr |= ADRDY;
            }
        } else {
            if value & ADCAL != 0 || config != self.cr & !ADEN {
                return Err(RegisterError::State);
            }
            if value & ADSTART != 0 {
                if value & ADDIS != 0
                    || (0..=(self.sqr1 & 3))
                        .any(|rank| self.pcsel & (1 << channel(self.sqr1, rank)) == 0)
                {
                    return Err(RegisterError::State);
                }
                config |= ADSTART;
                self.rank = 0;
            }
            if value & ADDIS == 0 {
                config |= ADEN;
            }
        }
        self.cr = config;
        self.isr = (self.isr & !LDORDY) | if config & ADVREGEN != 0 { LDORDY } else { 0 };
        Ok(())
    }

    /// Finish the current rank. Reject idle completion and overrun of unread data.
    /// The last rank sets EOS and clears ADSTART.
    pub fn complete_conversion(&mut self) -> Result<(), RegisterError> {
        if self.cr & ADSTART == 0 || self.isr & EOC != 0 {
            return Err(RegisterError::State);
        }
        let input = self.samples[channel(self.sqr1, self.rank) as usize];
        let shift = [0, 2, 4, 6, 0, 2, 4, 8][((self.cfgr >> 2) & 7) as usize];
        self.dr = u32::from(input) >> shift;
        self.isr |= EOC | EOSMP;
        if self.rank == self.sqr1 & 3 {
            self.isr |= EOS;
            self.cr &= !ADSTART;
        } else {
            self.rank += 1;
        }
        Ok(())
    }
}

fn channel(sequence: u32, rank: u32) -> u32 {
    sequence >> (6 * (rank + 1)) & 31
}
