//! CRC calculation unit, RM0468 Rev 3 §§21.3.3 and 21.4.1–5.

use super::RegisterError;

/// Programmable CRC at 0x5802_4c00. Each data write completes synchronously.
/// The hardware supplies the remainder without a final XOR.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CrcUnit {
    remainder: u32,
    idr: u32,
    cr: u32,
    init: u32,
    pol: u32,
}

impl Default for CrcUnit {
    fn default() -> Self {
        Self {
            remainder: u32::MAX,
            idr: 0,
            cr: 0,
            init: u32::MAX,
            pol: 0x04c1_1db7,
        }
    }
}

impl CrcUnit {
    fn width(&self) -> u32 {
        [32, 16, 8, 7][(self.cr >> 3 & 3) as usize]
    }

    fn mask(&self) -> u32 {
        u32::MAX >> (32 - self.width())
    }

    /// Read a register. REV_OUT reverses only the active remainder bits.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 if self.cr & 0x80 != 0 => self.remainder.reverse_bits() >> (32 - self.width()),
            0 => self.remainder & self.mask(),
            4 => self.idr,
            8 => self.cr,
            0x10 => self.init,
            0x14 => self.pol,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Write a register. Writing INIT or setting RESET reloads the remainder and preserves IDR.
    /// Even polynomials and reserved CR bits are rejected.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0 => return self.feed(value, 32),
            4 => self.idr = value,
            8 if value & !0xf9 == 0 => {
                self.cr = value & !1;
                if value & 1 != 0 {
                    self.remainder = self.init;
                }
            }
            0x10 => {
                self.init = value;
                self.remainder = value;
            }
            0x14 if value & 1 != 0 => self.pol = value,
            8 | 0x14 => return Err(RegisterError::Configuration),
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    /// Feed two bytes to DR in one transfer. Word reversal requires a full word.
    pub fn write16(&mut self, offset: u32, value: u16) -> Result<(), RegisterError> {
        if offset != 0 {
            return Err(RegisterError::Access);
        }
        self.feed(value.into(), 16)
    }

    /// Feed one byte to DR. Only no reversal and byte reversal apply.
    pub fn write8(&mut self, offset: u32, value: u8) -> Result<(), RegisterError> {
        if offset != 0 {
            return Err(RegisterError::Access);
        }
        self.feed(value.into(), 8)
    }

    fn feed(&mut self, value: u32, bits: u32) -> Result<(), RegisterError> {
        let group = [1, 8, 16, 32][(self.cr >> 5 & 3) as usize];
        if group > bits {
            return Err(RegisterError::Configuration);
        }
        let top = self.width() - 1;
        // The high group enters first. XOR with group-1 reverses indices within each group.
        for bit in (0..bits).rev() {
            let input = value >> (bit ^ (group - 1));
            let feedback = (input ^ (self.remainder >> top)) & 1;
            self.remainder <<= 1;
            if feedback != 0 {
                self.remainder ^= self.pol;
            }
        }
        self.remainder &= self.mask();
        Ok(())
    }
}
