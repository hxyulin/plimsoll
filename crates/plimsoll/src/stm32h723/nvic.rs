//! STM32H723 interrupt selection. RM0468 Rev 3 §19.1, PM0253 Rev 6 §§2.4, 4.2 and 4.3.

use super::RegisterError;

/// Configurable exception sources wired into the model.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Exception {
    /// The PendSV system exception.
    PendSv,
    /// The system timer exception.
    SysTick,
    /// An external line identified by its zero-based NVIC position.
    External(u16),
}

impl Exception {
    /// Vector index, including the 16 core slots. Validate external sources through the NVIC
    /// before using this as a vector address.
    pub const fn number(self) -> u16 {
        match self {
            Self::PendSv => 14,
            Self::SysTick => 15,
            Self::External(irq) => irq.saturating_add(16),
        }
    }
}

/// Privileged, little-endian NVIC with SysTick and PendSV in the same priority domain.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Nvic {
    banks: [Bank; 6],
    system_pending: u32,
    system_priorities: [u8; 4],
    grouping: u8,
    stack: Vec<Exception>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Bank {
    enable: u32,
    pending: u32,
    level: u32,
    priority: [u8; 32],
}

// RM0468 Table 140 has gaps. DS13313 Table 1 also excludes CRYP and OTFDEC1/2.
// IRQ 80 remains wired to the RNG. Count channels, not the highest vector index.
fn wired(irq: u16) -> bool {
    matches!(irq, 0..=41 | 43..=63 | 68..=78 | 80..=90 | 92..=97 | 102
        | 110..=113 | 115..=120 | 122 | 124..=125 | 127..=142 | 144..=147 | 149..=150 | 153..=162)
}

const PENDSV: u32 = 1 << 28;
const SYSTICK: u32 = 1 << 26;
const PENDSV_CLEAR: u32 = 1 << 27;
const SYSTICK_CLEAR: u32 = 1 << 25;

enum Command {
    Enable,
    Disable,
    SetPending,
    ClearPending,
}

enum Register {
    Command(usize, Command),
    Active(usize),
    Priority(u16),
    Shpr3,
    Stir,
    Icsr,
    Aircr,
}

// PM0253 Tables 40 and 50. Return the priority byte lane for subword transfers.
fn decode(addr: u32, len: usize) -> Result<(Register, usize), RegisterError> {
    let lane = (addr & 3) as usize;
    if !matches!(len, 1 | 2 | 4) || !lane.is_multiple_of(len) {
        return Err(RegisterError::Access);
    }
    let word = addr & !3;
    let bank = ((word >> 2) & 7) as usize;
    let reg = match word {
        0xe000_e400..=0xe000_e4a0 => Register::Priority((word - 0xe000_e400) as u16),
        0xe000_ed20 => Register::Shpr3,
        _ if len != 4 => return Err(RegisterError::Access),
        0xe000_e100..=0xe000_e114 => Register::Command(bank, Command::Enable),
        0xe000_e180..=0xe000_e194 => Register::Command(bank, Command::Disable),
        0xe000_e200..=0xe000_e214 => Register::Command(bank, Command::SetPending),
        0xe000_e280..=0xe000_e294 => Register::Command(bank, Command::ClearPending),
        0xe000_e300..=0xe000_e314 => Register::Active(bank),
        0xe000_ef00 => Register::Stir,
        0xe000_ed04 => Register::Icsr,
        0xe000_ed0c => Register::Aircr,
        _ => return Err(RegisterError::Access),
    };
    Ok((reg, lane))
}

fn lines(bank: usize, mut bits: u32) -> impl Iterator<Item = u16> {
    core::iter::from_fn(move || {
        if bits == 0 {
            return None;
        }
        let irq = bank as u16 * 32 + bits.trailing_zeros() as u16;
        bits &= bits - 1;
        Some(irq)
    })
}

impl Nvic {
    fn line(&mut self, irq: u16) -> Result<(&mut Bank, u32), RegisterError> {
        if !wired(irq) {
            return Err(RegisterError::Configuration);
        }
        Ok((&mut self.banks[usize::from(irq / 32)], 1 << (irq % 32)))
    }

    /// Latch one pulse or software request. Additional pulses coalesce until entry or clear.
    ///
    /// # Errors
    ///
    /// Rejects unwired external interrupt numbers.
    pub fn pend(&mut self, exception: Exception) -> Result<(), RegisterError> {
        match exception {
            Exception::External(irq) => {
                let (bank, bit) = self.line(irq)?;
                bank.pending |= bit;
            }
            Exception::SysTick => self.system_pending |= SYSTICK,
            Exception::PendSv => self.system_pending |= PENDSV,
        }
        Ok(())
    }

    /// Sample an external line after combining all sources connected to it.
    ///
    /// Sample again after an ISR acknowledges the peripheral, before calling [Self::complete].
    /// A rising edge latches even while active. A held level waits until return (PM0253 §4.2.9).
    ///
    /// # Errors
    ///
    /// Rejects unwired external interrupt numbers.
    pub fn set_level(&mut self, irq: u16, high: bool) -> Result<(), RegisterError> {
        let (bank, bit) = self.line(irq)?;
        if high {
            if bank.level & bit == 0 {
                bank.pending |= bit;
            }
            bank.level |= bit;
        } else {
            bank.level &= !bit;
        }
        Ok(())
    }

    fn priority(&self, source: Exception) -> u8 {
        match source {
            Exception::External(irq) => {
                self.banks[usize::from(irq / 32)].priority[usize::from(irq % 32)]
            }
            Exception::SysTick => self.system_priorities[3],
            Exception::PendSv => self.system_priorities[2],
        }
    }

    fn highest_pending(&self) -> Option<Exception> {
        let rank = |source: Exception| (self.priority(source), source.number());
        let mut best = None;
        let mut consider = |source| {
            if best.is_none_or(|other| rank(source) < rank(other)) {
                best = Some(source);
            }
        };
        if self.system_pending & PENDSV != 0 {
            consider(Exception::PendSv);
        }
        if self.system_pending & SYSTICK != 0 {
            consider(Exception::SysTick);
        }
        for (index, bank) in self.banks.iter().enumerate() {
            for irq in lines(index, bank.pending & bank.enable) {
                consider(Exception::External(irq));
            }
        }
        best
    }

    /// Select a pending handler without committing entry. PRIMASK masks every modeled source.
    ///
    /// Only the group priority can preempt. The full priority and vector index rank pending
    /// sources (PM0253 §§2.4.5–6, Table 56). BASEPRI and FAULTMASK are assumed clear.
    pub fn select(&self, primask: bool) -> Option<Exception> {
        if primask {
            return None;
        }
        let source = self.highest_pending()?;
        let group = |exception| u16::from(self.priority(exception)) >> (self.grouping + 1);
        self.stack
            .iter()
            .all(|&active| group(source) < group(active))
            .then_some(source)
    }

    /// The innermost handler, or [None] in Thread mode.
    pub fn active(&self) -> Option<Exception> {
        self.stack.last().copied()
    }

    /// Commit a successful CPU entry, using the same PRIMASK supplied during selection.
    ///
    /// # Errors
    ///
    /// Rejects a stale, masked or out-of-order selection before changing state.
    pub fn accept(&mut self, exception: Exception, primask: bool) -> Result<(), RegisterError> {
        if self.select(primask) != Some(exception) {
            return Err(RegisterError::State);
        }
        match exception {
            Exception::External(irq) => {
                let (bank, bit) = self.line(irq)?;
                bank.pending &= !bit;
            }
            Exception::SysTick => self.system_pending &= !SYSTICK,
            Exception::PendSv => self.system_pending &= !PENDSV,
        }
        self.stack.push(exception);
        Ok(())
    }

    /// End the innermost handler and resample a level that remains asserted on return.
    ///
    /// # Errors
    ///
    /// Rejects returns in Thread mode or from any other handler.
    pub fn complete(&mut self, exception: Exception) -> Result<(), RegisterError> {
        if self.active() != Some(exception) {
            return Err(RegisterError::State);
        }
        if let Exception::External(irq) = exception {
            let (bank, bit) = self.line(irq)?;
            bank.pending |= bank.level & bit;
        }
        self.stack.pop();
        Ok(())
    }

    fn active_bits(&self, bank: usize) -> u32 {
        let mut bits = 0;
        for &source in &self.stack {
            if let Exception::External(irq) = source
                && usize::from(irq / 32) == bank
            {
                bits |= 1 << (irq % 32);
            }
        }
        bits
    }

    fn icsr(&self) -> u32 {
        // VECTPENDING is independent of PRIMASK and current execution priority.
        let pending = self.highest_pending().map_or(0, Exception::number);
        let active = self.active().map_or(0, Exception::number);
        let any_irq = self.banks.iter().any(|bank| bank.pending != 0);
        self.system_pending
            | (u32::from(any_irq) << 22)
            | (u32::from(pending) << 12)
            | (u32::from(self.stack.len() < 2) << 11)
            | u32::from(active)
    }

    /// Read a privileged register at an absolute address. Only priorities allow subword reads.
    ///
    /// # Errors
    ///
    /// Unsupported registers, widths, directions and misaligned transfers leave `dst` unchanged.
    pub fn read(&self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        let (reg, lane) = decode(addr, dst.len())?;
        let word = match reg {
            Register::Command(i, Command::Enable | Command::Disable) => self.banks[i].enable,
            Register::Command(i, Command::SetPending | Command::ClearPending) => {
                self.banks[i].pending
            }
            Register::Active(i) => self.active_bits(i),
            Register::Priority(irq) => {
                let index = usize::from(irq % 32) + lane;
                let priority = &self.banks[usize::from(irq / 32)].priority;
                dst.copy_from_slice(&priority[index..index + dst.len()]);
                return Ok(());
            }
            Register::Shpr3 => u32::from_le_bytes(self.system_priorities),
            Register::Stir => return Err(RegisterError::Access),
            Register::Icsr => self.icsr(),
            Register::Aircr => 0xfa05_0000 | (u32::from(self.grouping) << 8),
        };
        dst.copy_from_slice(&word.to_le_bytes()[lane..lane + dst.len()]);
        Ok(())
    }

    fn write_icsr(&mut self, value: u32) -> Result<(), RegisterError> {
        // PM0253 Table 53 makes simultaneous set and clear unpredictable. Read-only fields
        // may be copied back by a read-modify-write and have no effect.
        let set = value & (PENDSV | SYSTICK);
        let clear = (value & (PENDSV_CLEAR | SYSTICK_CLEAR)) << 1;
        if set & clear != 0 || value & !0x1e5f_f9ff != 0 {
            return Err(RegisterError::Configuration);
        }
        self.system_pending = (self.system_pending & !clear) | set;
        Ok(())
    }

    /// Write a privileged register at an absolute address. Priorities retain bits 7–4.
    ///
    /// # Errors
    ///
    /// Rejects unsupported transfers, unmodeled bits, unwired lines and contradictory
    /// pending commands before changing state. An incorrect AIRCR key is ignored.
    pub fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), RegisterError> {
        let (reg, lane) = decode(addr, src.len())?;
        let mut bytes = [0; 4];
        bytes[lane..lane + src.len()].copy_from_slice(src);
        let value = u32::from_le_bytes(bytes);
        match reg {
            Register::Command(i, command) => {
                if !lines(i, value).all(wired) {
                    return Err(RegisterError::Configuration);
                }
                let bank = &mut self.banks[i];
                match command {
                    Command::Enable => bank.enable |= value,
                    Command::Disable => bank.enable &= !value,
                    Command::SetPending => bank.pending |= value,
                    Command::ClearPending => bank.pending &= !(value & !bank.level),
                }
            }
            Register::Active(_) => return Err(RegisterError::Access),
            Register::Priority(irq) => {
                let first = irq + lane as u16;
                if src
                    .iter()
                    .enumerate()
                    .any(|(i, &byte)| byte != 0 && !wired(first + i as u16))
                {
                    return Err(RegisterError::Configuration);
                }
                let priority = &mut self.banks[usize::from(irq / 32)].priority;
                let start = usize::from(first % 32);
                for (byte, &value) in priority[start..].iter_mut().zip(src) {
                    *byte = value & 0xf0;
                }
            }
            Register::Shpr3 => {
                if value & 0xffff != 0 {
                    return Err(RegisterError::Configuration);
                }
                for (byte, &value) in self.system_priorities[lane..].iter_mut().zip(src) {
                    *byte = value & 0xf0;
                }
            }
            Register::Stir => {
                if value > 239 {
                    return Err(RegisterError::Configuration);
                }
                self.pend(Exception::External(value as u16))?;
            }
            Register::Icsr => self.write_icsr(value)?,
            Register::Aircr if value >> 16 != 0x05fa => {}
            Register::Aircr => {
                if value & 0xf8ff != 0 {
                    return Err(RegisterError::Configuration);
                }
                self.grouping = ((value >> 8) & 7) as u8;
            }
        }
        Ok(())
    }
}
