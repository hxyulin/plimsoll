//! RM0468 Rev 3 §§51.4.4–9, 51.4.15, 51.6, 51.7.1–10, 51.7.16 and 51.7.20.
//! Serialized clock and bus inputs omit the races in ES0491 Rev 9 §2.17.

use super::RegisterError;
use crate::stm32h723::{Rcc, RtcBackup};

const INIT: u32 = 1 << 7;
const INITF: u32 = 1 << 6;
const RSF: u32 = 1 << 5;
const INITS: u32 = 1 << 4;
const ALARMS: u32 = 0x300;
const TAMP1F: u32 = 1 << 13;
const TAMP3F: u32 = 1 << 15;
const DAY: u32 = 86400;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Protection {
    Locked,
    FirstKey,
    Unlocked,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Date {
    year: u32,
    month: u32,
    day: u32,
    weekday: u32,
}

impl Date {
    fn from_register(value: u32) -> Result<Self, RegisterError> {
        let date = Self {
            year: decimal(value >> 16, 99)?,
            month: decimal(value >> 8 & 31, 12)?,
            day: decimal(value & 63, 31)?,
            weekday: value >> 13 & 7,
        };
        if date.weekday == 0 || date.month == 0 || date.day == 0 || date.day > date.days() {
            return Err(RegisterError::Configuration);
        }
        Ok(date)
    }

    fn register(self) -> u32 {
        bcd(self.year) << 16 | self.weekday << 13 | bcd(self.month) << 8 | bcd(self.day)
    }

    fn days(self) -> u32 {
        match self.month {
            2 if self.year.is_multiple_of(4) => 29,
            2 => 28,
            4 | 6 | 9 | 11 => 30,
            _ => 31,
        }
    }

    fn advance(&mut self) {
        self.weekday = self.weekday % 7 + 1;
        self.day += 1;
        if self.day > self.days() {
            self.day = 1;
            self.month += 1;
            if self.month > 12 {
                self.month = 1;
                self.year = (self.year + 1) % 100;
            }
        }
    }
}

fn bcd(value: u32) -> u32 {
    ((value / 10) << 4) | (value % 10)
}

fn decimal(value: u32, max: u32) -> Result<u32, RegisterError> {
    let result = (value >> 4) * 10 + (value & 15);
    if value & 15 > 9 || result > max {
        return Err(RegisterError::Configuration);
    }
    Ok(result)
}

fn time(seconds: u32) -> u32 {
    bcd(seconds / 3600) << 16 | bcd(seconds / 60 % 60) << 8 | bcd(seconds % 60)
}

fn validate_alarm(value: u32) -> Result<(), RegisterError> {
    for (shift, limit) in [(0, 59), (8, 59), (16, 23)] {
        let field = value >> shift & 0xff;
        if field & 0x80 == 0 {
            decimal(field, limit)?;
        }
    }
    if value >> 31 == 0 {
        let day = value >> 24;
        if day & 0x40 == 0 {
            if decimal(day, 31)? == 0 {
                return Err(RegisterError::Configuration);
            }
        } else if !(1..=7).contains(&(day & 15)) {
            return Err(RegisterError::Configuration);
        }
    }
    Ok(())
}

fn matches_alarm(alarm: u32, date: Date, first: u32, last: u32) -> bool {
    if alarm >> 31 == 0 {
        let day = alarm >> 24;
        if day & 0x40 == 0 {
            if day != bcd(date.day) {
                return false;
            }
        } else if day & 15 != date.weekday {
            return false;
        }
    }
    // Only test seconds on matching days, until the first match latches the flag.
    let mut mask = 0;
    for shift in [0, 8, 16] {
        if alarm >> shift & 0x80 == 0 {
            mask |= 0x7f << shift;
        }
    }
    (first..=last).any(|s| (time(s) ^ alarm) & mask == 0)
}

/// 24-hour RTC at 0x5800_4000 with alarms, hardware tamper inputs 1 and 3, and backup words.
/// Bus access assumes RTCAPBEN and DBP except where an explicit [Rcc] is supplied.
/// INITF and alarm writability change synchronously. Time starts on leaving initialization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RtcCalendar {
    protection: Protection,
    initialized: bool,
    init: bool,
    rsf: bool,
    cr: u32,
    flags: u32,
    prer: u32,
    phase: u64,
    seconds: u32,
    date: Date,
    shadow_date: Option<u32>,
    shadow_time: Option<u32>,
    alarms: [u32; 2],
    tafcr: u32,
    backup: RtcBackup,
}

impl Default for RtcCalendar {
    fn default() -> Self {
        Self {
            protection: Protection::Locked,
            initialized: false,
            init: false,
            rsf: false,
            cr: 0,
            flags: 0,
            prer: 0x007f_00ff,
            phase: 0,
            seconds: 0,
            date: Date {
                year: 0,
                month: 1,
                day: 1,
                weekday: 1,
            },
            shadow_date: None,
            shadow_time: None,
            alarms: [0; 2],
            tafcr: 0,
            backup: RtcBackup::default(),
        }
    }
}

impl RtcCalendar {
    /// Shared alarm A/B vector after EXTI routing.
    pub const ALARM_IRQ: u8 = 41;
    /// Tamper/timestamp vector after EXTI routing.
    pub const TAMPER_IRQ: u8 = 2;

    /// Alarm interrupt level before EXTI gating.
    pub fn alarm_interrupt_pending(&self) -> bool {
        self.flags & ALARMS & (self.cr >> 4) != 0
    }

    /// Tamper interrupt level before EXTI gating.
    pub fn tamper_interrupt_pending(&self) -> bool {
        self.flags & (TAMP1F | TAMP3F) != 0 && self.tafcr & 4 != 0
    }

    /// Deliver an already qualified RTC_TAMP1 or RTC_TAMP3 event. Disabled inputs are ignored.
    pub fn tamper(&mut self, input: u8) -> Result<(), RegisterError> {
        let (enable, flag) = match input {
            1 => (1, TAMP1F),
            3 => (1 << 5, TAMP3F),
            _ => return Err(RegisterError::Configuration),
        };
        if self.tafcr & enable != 0 {
            self.flags |= flag;
            self.backup.backup_domain_reset();
        }
        Ok(())
    }

    /// Read a backup register at RTC offset 0x50–0xcc with the current clock gate.
    pub fn read_backup(&self, offset: u32, rcc: &Rcc) -> Result<u32, RegisterError> {
        self.backup.read32(offset, rcc)
    }

    /// Write a backup word subject to DBP. A pending tamper flag holds all words in reset.
    pub fn write_backup(
        &mut self,
        offset: u32,
        value: u32,
        rcc: &Rcc,
    ) -> Result<(), RegisterError> {
        let held = self.flags & (TAMP1F | TAMP3F) != 0;
        self.backup
            .write32(offset, if held { 0 } else { value }, rcc)
    }

    fn status(&self) -> u32 {
        let mut status = self.flags | 4;
        if self.init {
            status |= INIT | INITF;
        } else {
            status |= !(self.cr >> 8) & 3;
        }
        if self.date.year != 0 {
            status |= INITS;
        }
        if self.rsf {
            status |= RSF;
        }
        status
    }

    /// Read an aligned word. SSR freezes TR and DR, TR freezes DR, and DR releases both.
    /// The write-protection key reads zero.
    pub fn read32(&mut self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => {
                self.shadow_date.get_or_insert(self.date.register());
                self.shadow_time.unwrap_or_else(|| time(self.seconds))
            }
            4 => {
                self.shadow_time = None;
                self.shadow_date
                    .take()
                    .unwrap_or_else(|| self.date.register())
            }
            8 => self.cr,
            0x0c => self.status(),
            0x10 => self.prer,
            0x1c => self.alarms[0],
            0x20 => self.alarms[1],
            0x24 => 0,
            0x28 => {
                self.shadow_date.get_or_insert(self.date.register());
                self.shadow_time.get_or_insert(time(self.seconds));
                if self.initialized {
                    (self.prer & 0x7fff) - self.phase as u32 / ((self.prer >> 16) + 1)
                } else {
                    0
                }
            }
            0x40 => self.tafcr,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Write a register. Unlock with 0xca then 0x53 at WPR. Protected writes are ignored.
    /// ISR flags clear on writing zero. Configure the calendar and prescalers in INIT mode.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let mask = match offset {
            0 => 0x003f_7f7f,
            4 => 0x00ff_ff3f,
            8 => 0x3300,
            0x0c => 0x0000_a3ff,
            0x10 => 0x007f_7fff,
            0x1c | 0x20 => 0xffbf_ffff,
            0x24 => 0xff,
            0x40 => 0x67,
            _ => return Err(RegisterError::Access),
        };
        if value & !mask != 0 {
            return Err(RegisterError::Configuration);
        }
        match offset {
            0x24 => {
                self.protection = match (self.protection, value) {
                    (Protection::FirstKey, 0x53) => Protection::Unlocked,
                    (_, 0xca) => Protection::FirstKey,
                    _ => Protection::Locked,
                };
            }
            0x40 => self.tafcr = value,
            0x0c => {
                // §51.4.8 exempts ISR[13:8] from write protection.
                self.flags &= value | TAMP3F;
                if self.protection == Protection::Unlocked {
                    self.flags &= value;
                    self.rsf &= value & RSF != 0;
                    let init = value & INIT != 0;
                    if init != self.init {
                        self.shadow_date = None;
                        self.shadow_time = None;
                        self.phase = 0;
                        self.rsf = false;
                        self.init = init;
                        self.initialized = !init;
                    }
                }
            }
            _ if self.protection != Protection::Unlocked => {}
            0 | 4 | 0x10 if !self.init => return Err(RegisterError::State),
            0 => {
                self.seconds = decimal(value >> 16, 23)? * 3600
                    + decimal(value >> 8 & 127, 59)? * 60
                    + decimal(value & 127, 59)?;
            }
            4 => self.date = Date::from_register(value)?,
            8 => self.cr = value,
            0x10 => self.prer = value,
            0x1c | 0x20 => {
                let index = ((offset - 0x1c) / 4) as usize;
                if !self.init && self.cr & (0x100 << index) != 0 {
                    return Err(RegisterError::State);
                }
                validate_alarm(value)?;
                self.alarms[index] = value;
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Advance RTCCLK by an explicit number of cycles, preserving fractional seconds.
    /// Alarms latch even when a call advances past the matching second.
    pub fn advance_rtc_clocks(&mut self, clocks: u64) {
        if !self.initialized || clocks == 0 {
            return;
        }
        self.rsf = true;
        let divider = u64::from(((self.prer >> 16) + 1) * ((self.prer & 0x7fff) + 1));
        self.phase += clocks % divider;
        let mut elapsed = clocks / divider + self.phase / divider;
        self.phase %= divider;
        // A two-digit calendar repeats with its weekday after seven 100-year cycles.
        // Keep one complete cycle for alarm comparisons even on very large advances.
        const CYCLE: u64 = 7 * 36525 * DAY as u64;
        if elapsed > CYCLE {
            elapsed = CYCLE + elapsed % CYCLE;
        }
        while elapsed != 0 {
            let step = elapsed.min(u64::from(DAY - self.seconds)) as u32;
            let start = self.seconds + 1;
            self.seconds += step;
            self.check_alarms(start, self.seconds.min(DAY - 1));
            if self.seconds == DAY {
                self.seconds = 0;
                self.date.advance();
                self.check_alarms(0, 0);
            }
            elapsed -= u64::from(step);
        }
    }

    fn check_alarms(&mut self, first: u32, last: u32) {
        for (i, alarm) in self.alarms.iter().enumerate() {
            let flag = 0x100 << i;
            if self.cr & !self.flags & flag != 0 && matches_alarm(*alarm, self.date, first, last) {
                self.flags |= flag;
            }
        }
    }
}
