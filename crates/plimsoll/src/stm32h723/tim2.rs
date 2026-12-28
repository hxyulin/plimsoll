//! ST RM0468 Rev 3 §§44.3.1–2, 44.4.1, 44.4.4–6 and 44.4.12–19.

use super::RegisterError;

const CEN: u32 = 1;
const UDIS: u32 = 2;
const URS: u32 = 4;
const ARPE: u32 = 1 << 7;
const FLAGS: u32 = 0x1f; // UIF and CC1IF through CC4IF

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Base {
    psc: u16,
    arr: u32,
}

impl Default for Base {
    fn default() -> Self {
        Self {
            psc: 0,
            arr: u32::MAX,
        }
    }
}

/// Continuous edge-aligned TIM2 up-counter with four frozen output-compare channels.
///
/// Offsets are relative to TIM2. Supply kernel clocks before the prescaler. The caller
/// handles external clock gates, reset and routing the interrupt to the CPU.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tim2 {
    control: u32,
    interrupts: u32,
    status: u32,
    count: u32,
    phase: u32,
    active: Base,
    preload: Base,
    compare: [u32; 4],
    arr_matches: u32,
}

impl Tim2 {
    /// Read one aligned 32-bit register, including the software-visible ARR and PSC preloads.
    ///
    /// # Errors
    ///
    /// Returns [`RegisterError::Access`] for an unsupported register or direction.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0x00 => self.control,
            0x0c => self.interrupts,
            0x10 => self.status,
            0x24 => self.count,
            0x28 => self.preload.psc.into(),
            0x2c => self.preload.arr,
            0x34 | 0x38 | 0x3c | 0x40 => self.compare[((offset - 0x34) / 4) as usize],
            _ => return Err(RegisterError::Access),
        })
    }

    /// Read the 16-bit prescaler preload at offset 0x28 (RM0468 Rev 3 §44.4.13).
    pub fn read16(&self, offset: u32) -> Result<u16, RegisterError> {
        if offset != 0x28 {
            return Err(RegisterError::Access);
        }
        Ok(self.preload.psc)
    }

    /// Write the 16-bit prescaler preload at offset 0x28. It takes effect on update.
    pub fn write16(&mut self, offset: u32, value: u16) -> Result<(), RegisterError> {
        if offset != 0x28 {
            return Err(RegisterError::Access);
        }
        self.preload.psc = value;
        Ok(())
    }

    /// Write an aligned 32-bit register. Compare values take effect on the next counter edge.
    ///
    /// # Errors
    ///
    /// Rejects unsupported registers and configuration without modifying the timer.
    /// Keep CNT within the active period when writing CNT or ARR.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0 => {
                if value & !(CEN | UDIS | URS | ARPE) != 0 {
                    return Err(RegisterError::Configuration);
                }
                if value & ARPE == 0 && self.preload.arr != self.active.arr {
                    return Err(RegisterError::State);
                }
                self.control = value;
            }
            0x0c | 0x14 if value & !FLAGS != 0 => return Err(RegisterError::Configuration),
            0x0c => self.interrupts = value,
            0x10 => self.status &= value, // rc_w0
            0x14 => {
                self.status |= value & !1; // CCxG
                if value & 1 != 0 {
                    self.count = 0;
                    self.phase = 0;
                    self.arr_matches = 0;
                    if self.control & UDIS == 0 {
                        self.active = self.preload;
                        if self.control & URS == 0 {
                            self.status |= 1;
                        }
                    }
                }
            }
            0x24 if value > self.active.arr => return Err(RegisterError::State),
            0x24 => {
                self.count = value;
                self.arr_matches = 0;
            }
            0x28 => {
                self.preload.psc = u16::try_from(value).map_err(|_| RegisterError::Configuration)?
            }
            0x2c => {
                if self.control & ARPE == 0 {
                    if value < self.count {
                        return Err(RegisterError::State);
                    }
                    if self.active.arr != value {
                        self.arr_matches = 0;
                    }
                    self.active.arr = value;
                }
                self.preload.arr = value;
            }
            0x34 | 0x38 | 0x3c | 0x40 => {
                self.compare[((offset - 0x34) / 4) as usize] = value;
            }
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    /// Whether any latched update or compare flag has its interrupt enabled.
    pub fn interrupt_pending(&self) -> bool {
        self.status & self.interrupts != 0
    }

    /// Consume kernel clocks, retaining partial prescaler cycles across calls.
    pub fn advance_clocks(&mut self, clocks: u32) {
        if self.control & CEN == 0 || self.active.arr == 0 {
            return;
        }
        let divider = u64::from(self.active.psc) + 1;
        let available = u64::from(clocks) + u64::from(self.phase);
        let wrap = u64::from(self.active.arr - self.count) + 1;
        if available < wrap * divider {
            self.phase = (available % divider) as u32;
            self.compare_until(self.count + (available / divider) as u32);
            return;
        }

        self.compare_until(self.active.arr);
        for (index, &target) in self.compare.iter().enumerate() {
            // ES0491 Rev 9 §2.14.2: if CCR changes from ARR to zero after an ARR
            // match, the next edge wraps CNT to zero but misses that compare event.
            let matched_zero = target == 0 && self.arr_matches & (2 << index) == 0;
            if matched_zero || target > self.active.arr {
                self.status |= 2 << index;
            }
        }
        self.count = 0;
        self.phase = 0;
        self.arr_matches = 0;
        if self.control & UDIS == 0 {
            self.status |= 1;
            self.active = self.preload;
        }
        if self.active.arr == 0 {
            return;
        }

        // Only the first wrap can change the period in a single call. A complete
        // subsequent period crosses every compare value or its overflow fallback.
        let remaining = available - wrap * divider;
        let divider = u64::from(self.active.psc) + 1;
        let period = u64::from(self.active.arr) + 1;
        self.phase = (remaining % divider) as u32;
        let ticks = remaining / divider;
        if ticks >= period {
            self.status |= FLAGS & !1;
        }
        self.compare_until((ticks % period) as u32);
    }

    fn compare_until(&mut self, end: u32) {
        if end == self.count {
            return;
        }
        self.arr_matches = 0;
        for (index, &target) in self.compare.iter().enumerate() {
            if self.count < target && target <= end {
                let flag = 2 << index;
                self.status |= flag;
                if target == end && end == self.active.arr {
                    self.arr_matches |= flag;
                }
            }
        }
        self.count = end;
    }
}
