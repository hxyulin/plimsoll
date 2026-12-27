//! Software-start IWDG1. RM0468 Rev 3 §§50.2, 50.3.3, 50.3.6 and 50.4.1–5.

use super::RegisterError;

const MAX: u32 = 0xfff;

/// Independent watchdog driven by explicit LSI cycles. Offsets are relative to IWDG1.
///
/// Settings take effect on write. Each busy flag lasts five LSI cycles, the upper
/// bound in §50.4.4. The caller decides when debug or low-power operation stops time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Iwdg {
    unlocked: bool,
    pr: u32,
    reload: u32,
    window: u32,
    busy: [u8; 3],
    // Zero latches an early reload until the caller observes reset.
    remaining: Option<u64>,
}

impl Default for Iwdg {
    fn default() -> Self {
        Self {
            unlocked: false,
            pr: 0,
            reload: MAX,
            window: MAX,
            busy: [0; 3],
            remaining: None,
        }
    }
}

impl Iwdg {
    /// Read a word. KR reads zero. Unknown or misaligned offsets return an access error.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => 0,
            4 => self.pr,
            8 => self.reload,
            12 => self
                .busy
                .iter()
                .enumerate()
                .fold(0, |flags, (i, &left)| flags | (u32::from(left != 0) << i)),
            16 => self.window,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Read the low halfword of an implemented register.
    pub fn read16(&self, offset: u32) -> Result<u16, RegisterError> {
        Ok(self.read32(offset)? as u16)
    }

    /// Write the low halfword with the same checks as [Self::write32].
    pub fn write16(&mut self, offset: u32, value: u16) -> Result<(), RegisterError> {
        self.write32(offset, value.into())
    }

    /// Write KR or a protected setting. Only 0x5555 unlocks. Every other key relocks.
    ///
    /// Valid protected writes while locked have no effect (§50.3.6). Reject reserved
    /// bits, unknown registers, writes to SR and a second unlocked write while busy.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let (index, mask) = match offset {
            0 if value <= 0xffff => {
                self.key(value);
                return Ok(());
            }
            0 => return Err(RegisterError::Configuration),
            4 => (0, 7),
            8 => (1, MAX),
            16 => (2, MAX),
            _ => return Err(RegisterError::Access),
        };
        if value > mask {
            return Err(RegisterError::Configuration);
        }
        if !self.unlocked {
            return Ok(());
        }
        if self.busy[index] != 0 {
            return Err(RegisterError::State);
        }
        self.busy[index] = 5;
        match offset {
            4 => {
                let old = self.divider();
                self.pr = value;
                let new = self.divider();
                if old != new {
                    self.remaining = self.remaining.map(|left| left.div_ceil(old) * new);
                }
            }
            8 => self.reload = value,
            _ => {
                if self.window != value && self.remaining.is_some_and(|left| left > 0) {
                    self.remaining = Some(self.period(self.reload));
                }
                self.window = value;
            }
        }
        Ok(())
    }

    fn divider(&self) -> u64 {
        4 << self.pr.min(6)
    }

    fn period(&self, count: u32) -> u64 {
        u64::from(count + 1) * self.divider()
    }

    fn key(&mut self, value: u32) {
        self.unlocked = value == 0x5555;
        match (value, self.remaining) {
            (0xcccc, None) => self.remaining = Some(self.period(MAX)),
            (0xaaaa, Some(left)) if left > 0 => {
                self.remaining = Some(if left > self.period(self.window) {
                    0
                } else {
                    self.period(self.reload)
                });
            }
            _ => {}
        }
    }

    /// Consume LSI cycles. Return true once on underflow or an early reload and
    /// restore reset state. Supply zero cycles to observe an immediate window reset.
    pub fn advance_lsi_cycles(&mut self, cycles: u64) -> bool {
        for left in &mut self.busy {
            *left = left.saturating_sub(cycles.min(5) as u8);
        }
        let Some(left) = &mut self.remaining else {
            return false;
        };
        if cycles >= *left {
            *self = Self::default();
            return true;
        }
        *left -= cycles;
        false
    }
}
