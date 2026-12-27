//! RM0468 Rev 3 §§6.8.1, 8.4.6, 8.7.47 and 51.7.20.

use super::{Rcc, RegisterError};

/// The 32 RTC backup words, using offsets relative to RTC. Keep this instance
/// across [Rcc::warm_reset]. A backup domain reset is a separate external event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RtcBackup {
    words: [u32; 32],
}

impl RtcBackup {
    fn index(offset: u32, rcc: &Rcc) -> Result<usize, RegisterError> {
        if !(0x50..=0xcc).contains(&offset) || !offset.is_multiple_of(4) {
            return Err(RegisterError::Access);
        }
        if !rcc.rtc_clock_enabled() {
            return Err(RegisterError::State);
        }
        Ok(((offset - 0x50) / 4) as usize)
    }

    /// Read one aligned backup word with RTCAPBEN set. Reads do not require DBP.
    pub fn read32(&self, offset: u32, rcc: &Rcc) -> Result<u32, RegisterError> {
        Ok(self.words[Self::index(offset, rcc)?])
    }

    /// Write one aligned backup word with RTCAPBEN set. Protected writes are ignored.
    /// A gated clock or unsupported address returns an error.
    pub fn write32(&mut self, offset: u32, value: u32, rcc: &Rcc) -> Result<(), RegisterError> {
        let i = Self::index(offset, rcc)?;
        if rcc.backup_writable() {
            self.words[i] = value;
        }
        Ok(())
    }

    /// Clear all words on an externally supplied backup domain reset.
    pub fn backup_domain_reset(&mut self) {
        self.words.fill(0);
    }
}
