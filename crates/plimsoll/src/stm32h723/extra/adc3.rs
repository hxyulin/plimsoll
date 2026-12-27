//! RM0468 Rev 3 Table 242, §§29.4.6–17, 29.4.22–26, 29.4.31–33, 29.6 and 29.7.1.
//! Assume revision Z (ES0491 Rev 9 §§2.10.7–10).

use super::RegisterError;

const ADEN: u32 = 1;
const ADDIS: u32 = 2;
const ADSTART: u32 = 4;
const ADSTP: u32 = 16;
const ADVREGEN: u32 = 1 << 28;
const DEEPPWD: u32 = 1 << 29;
const ADCAL: u32 = 1 << 31;
const ADRDY: u32 = 1;
const EOSMP: u32 = 2;
const EOC: u32 = 4;
const EOS: u32 = 8;
const OVR: u32 = 16;
const OVRMOD: u32 = 1 << 12;
const CONT: u32 = 1 << 13;
const ALIGN: u32 = 1 << 15;

/// Twelve-bit ADC3 at 0x5802_6000. Single-ended software triggers use up to four ranks.
/// Regulator startup, calibration and enable/disable commands complete synchronously.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Adc3 {
    samples: [u16; 19],
    isr: u32,
    ier: u32,
    cr: u32,
    cfgr: u32,
    smpr: [u32; 2],
    sqr1: u32,
    dr: u32,
    ccr: u32,
    rank: u32,
}

impl Default for Adc3 {
    fn default() -> Self {
        Self {
            samples: [0; 19],
            isr: 0,
            ier: 0,
            cr: DEEPPWD,
            cfgr: 1 << 31,
            smpr: [0; 2],
            sqr1: 0,
            dr: 0,
            ccr: 0,
            rank: 0,
        }
    }
}

impl Adc3 {
    /// Address of the 16-bit factory reference code at 30 °C (DS13313 Rev 5 Table 18).
    pub const VREFINT_CAL: u32 = 0x1ff1_e860;
    /// Address of the 16-bit temperature code at 30 °C (DS13313 Rev 5 Table 90).
    pub const TS_CAL1: u32 = 0x1ff1_e820;
    /// Address of the 16-bit temperature code at 130 °C (DS13313 Rev 5 Table 90).
    pub const TS_CAL2: u32 = 0x1ff1_e840;

    /// ADC3 global interrupt number.
    pub const IRQ: u8 = 127;

    fn set_sample(&mut self, channel: usize, raw: u16) -> Result<(), RegisterError> {
        if raw > 4095 {
            return Err(RegisterError::Configuration);
        }
        self.samples[channel] = raw;
        Ok(())
    }

    /// Set a 12-bit raw sample on external input 0 through 15.
    pub fn set_channel(&mut self, channel: u8, raw: u16) -> Result<(), RegisterError> {
        if channel >= 16 {
            return Err(RegisterError::Configuration);
        }
        self.set_sample(channel.into(), raw)
    }

    /// Set the 12-bit sample after the battery divider on input 16.
    pub fn set_vbat_quarter_raw(&mut self, raw: u16) -> Result<(), RegisterError> {
        self.set_sample(16, raw)
    }

    /// Set the 12-bit temperature sensor sample on input 17.
    pub fn set_vsense_raw(&mut self, raw: u16) -> Result<(), RegisterError> {
        self.set_sample(17, raw)
    }

    /// Set the 12-bit internal reference sample on input 18.
    pub fn set_vrefint_raw(&mut self, raw: u16) -> Result<(), RegisterError> {
        self.set_sample(18, raw)
    }

    /// Whether any enabled status flag is set.
    pub fn interrupt_pending(&self) -> bool {
        self.ier & self.isr != 0
    }

    /// Whether DR requests DMA service. The model excludes external DMA end-of-transfer.
    pub fn dma_request(&self) -> bool {
        self.cfgr & 1 != 0 && self.isr & (EOC | OVR) == EOC
    }

    /// Read an aligned register. Reading DR clears EOC alone.
    pub fn read32(&mut self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.isr,
            4 => self.ier,
            8 => self.cr,
            0x0c => self.cfgr,
            0x14 => self.smpr[0],
            0x18 => self.smpr[1],
            0x30 => self.sqr1,
            0x40 => {
                self.isr &= !EOC;
                self.dr
            }
            0x308 => self.ccr,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Configure clocks while disabled and sequence fields while enabled and idle.
    /// ADC3 has no PCSEL. Starting requires every internal source in SQR1 to be enabled.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let mask = match offset {
            0 | 4 => 0x1f,
            8 => ADEN | ADDIS | ADSTART | ADSTP | ADVREGEN | DEEPPWD | ADCAL,
            0x0c => 0x8000_b01b,
            0x14 => 0x3fff_ffff,
            0x18 => 0x07ff_ffff,
            0x30 => 0x1f7d_f7c3,
            0x308 => 0x01ff_0000,
            _ => return Err(RegisterError::Access),
        };
        if value & !mask != 0 {
            return Err(RegisterError::Configuration);
        }
        match offset {
            0 => self.isr &= !value,
            8 => self.control(value)?,
            _ if self.cr & ADSTART != 0 => return Err(RegisterError::State),
            _ if offset != 0x308 && self.cr & ADEN == 0 => return Err(RegisterError::State),
            4 => self.ier = value,
            0x0c => self.cfgr = value,
            0x14 => self.smpr[0] = value,
            0x18 => self.smpr[1] = value,
            0x30 => {
                if (0..4).any(|rank| channel(value, rank) > 18) {
                    return Err(RegisterError::Configuration);
                }
                self.sqr1 = value;
            }
            0x308 => {
                if value >> 18 & 15 > 11 {
                    return Err(RegisterError::Configuration);
                }
                if self.cr & ADEN != 0 && (value ^ self.ccr) & 0x003f_0000 != 0 {
                    return Err(RegisterError::State);
                }
                self.ccr = value;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    fn control(&mut self, value: u32) -> Result<(), RegisterError> {
        let power = value & (ADVREGEN | DEEPPWD);
        if power == ADVREGEN | DEEPPWD {
            return Err(RegisterError::Configuration);
        }
        if self.cr & ADEN == 0 {
            if value & (ADDIS | ADSTART | ADSTP) != 0
                || value & (ADEN | ADCAL) == ADEN | ADCAL
                || (value & (ADEN | ADCAL) != 0 && self.cr & power & ADVREGEN == 0)
            {
                return Err(RegisterError::State);
            }
            self.cr = power | (value & ADEN);
            if value & ADEN != 0 {
                self.isr |= ADRDY;
            }
            return Ok(());
        }
        if power != ADVREGEN || value & ADCAL != 0 {
            return Err(RegisterError::State);
        }
        if self.cr & ADSTART != 0 {
            if value & ADSTP == 0 || value & ADDIS != 0 {
                return Err(RegisterError::State);
            }
            self.cr &= !ADSTART;
        } else if value & ADSTP != 0 || value & (ADDIS | ADSTART) == ADDIS | ADSTART {
            return Err(RegisterError::State);
        } else if value & ADDIS != 0 {
            self.cr &= !ADEN;
        } else if value & ADSTART != 0 {
            for rank in 0..=(self.sqr1 & 3) {
                let input = channel(self.sqr1, rank);
                let enable = match input {
                    16 => 1 << 24, // VBATEN
                    17 => 1 << 23, // TSEN
                    18 => 1 << 22, // VREFEN
                    _ => continue,
                };
                if self.ccr & enable == 0 {
                    return Err(RegisterError::State);
                }
            }
            self.rank = 0;
            self.cr |= ADSTART;
        }
        Ok(())
    }

    /// Sample one rank, raising EOSMP and EOC together. An unread conversion sets OVR.
    /// The last rank sets EOS and either restarts the sequence or clears ADSTART.
    pub fn complete_conversion(&mut self) -> Result<(), RegisterError> {
        if self.cr & ADSTART == 0 {
            return Err(RegisterError::State);
        }
        if self.isr & EOC != 0 {
            self.isr |= OVR;
        }
        if self.isr & EOC == 0 || self.cfgr & OVRMOD != 0 {
            let raw = self.samples[channel(self.sqr1, self.rank) as usize];
            let bits = 12 - 2 * (self.cfgr >> 3 & 3);
            self.dr = u32::from(raw) >> (12 - bits);
            if self.cfgr & ALIGN != 0 {
                // §29.4.26 aligns six-bit results within a byte.
                self.dr <<= if bits == 6 { 2 } else { 16 - bits };
            }
        }
        self.isr |= EOSMP | EOC;
        if self.rank == self.sqr1 & 3 {
            self.isr |= EOS;
            self.rank = 0;
            if self.cfgr & CONT == 0 {
                self.cr &= !ADSTART;
            }
        } else {
            self.rank += 1;
        }
        Ok(())
    }
}

fn channel(sqr1: u32, rank: u32) -> u32 {
    sqr1 >> (6 * (rank + 1)) & 31
}
