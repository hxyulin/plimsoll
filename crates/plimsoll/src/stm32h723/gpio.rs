//! STM32H723 output latch. See ST RM0468 Rev 3 §§11.3.4–5 and 11.4.6–7.

use core::fmt;

const ODR: u32 = 0x14;
const BSRR: u32 = 0x18;

/// An access outside the modeled GPIO register contract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum GpioError {
    /// Only byte, halfword and word transfers are modeled.
    Width,
    /// The transaction is not naturally aligned.
    Alignment,
    /// The offset falls outside the two modeled registers.
    Offset,
    /// The write sets a reserved output data bit.
    Reserved,
}

impl fmt::Display for GpioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Width => "unsupported GPIO transfer width",
            Self::Alignment => "unaligned GPIO transfer",
            Self::Offset => "unmodeled GPIO register",
            Self::Reserved => "reserved GPIO output bits must stay zero",
        })
    }
}

impl core::error::Error for GpioError {}

/// Output data and atomic set/reset registers of one clocked STM32H723 GPIO port.
///
/// Offsets are relative to the port base. The default state is the reset latch.
/// Physical pins and the input data register are outside this model.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct GpioOutput {
    pub(super) latch: u16,
}

impl GpioOutput {
    /// Read one little-endian bus transfer. BSRR always reads as zero.
    ///
    /// # Errors
    ///
    /// Returns a [`GpioError`] for an unsupported register, width or alignment.
    /// On failure the destination is unchanged.
    pub fn read(&self, offset: u32, dst: &mut [u8]) -> Result<(), GpioError> {
        let (register, lane) = decode(offset, dst.len())?;
        let word = match register {
            ODR => u32::from(self.latch),
            BSRR => 0,
            _ => return Err(GpioError::Offset),
        };
        dst.copy_from_slice(&word.to_le_bytes()[lane..lane + dst.len()]);
        Ok(())
    }

    /// Apply a little-endian transfer atomically. Set wins over reset on the same pin.
    ///
    /// # Errors
    ///
    /// Returns a [`GpioError`] for an unsupported access or a nonzero reserved ODR bit.
    /// On failure the latch is unchanged.
    pub fn write(&mut self, offset: u32, src: &[u8]) -> Result<(), GpioError> {
        let (register, lane) = decode(offset, src.len())?;
        let mut bytes = match register {
            ODR => u32::from(self.latch).to_le_bytes(),
            BSRR => [0; 4],
            _ => return Err(GpioError::Offset),
        };
        bytes[lane..lane + src.len()].copy_from_slice(src);
        let [a, b, c, d] = bytes;
        let low = u16::from_le_bytes([a, b]);
        let high = u16::from_le_bytes([c, d]);
        self.latch = if register == BSRR {
            (self.latch & !high) | low
        } else if high == 0 {
            low
        } else {
            return Err(GpioError::Reserved);
        };
        Ok(())
    }
}

// RM0468 §11.3. Each call is one aligned bus transaction. A CPU adapter must split
// an unaligned instruction into actual transfers if its architecture permits that.
pub(super) fn decode(offset: u32, len: usize) -> Result<(u32, usize), GpioError> {
    if !matches!(len, 1 | 2 | 4) {
        return Err(GpioError::Width);
    }
    let lane = (offset & 3) as usize;
    if !lane.is_multiple_of(len) {
        return Err(GpioError::Alignment);
    }
    Ok((offset & !3, lane))
}
