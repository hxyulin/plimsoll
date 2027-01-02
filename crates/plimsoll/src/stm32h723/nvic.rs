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
    system_priorities: [[u8; 4]; 3],
    grouping: u8,
    stack: ActiveStack,
}

const MAX_ACTIVE_DEPTH: usize = 32;

#[derive(Clone, Debug)]
struct ActiveStack {
    items: [Exception; MAX_ACTIVE_DEPTH],
    len: usize,
}

impl Default for ActiveStack {
    fn default() -> Self {
        Self {
            items: [Exception::PendSv; MAX_ACTIVE_DEPTH],
            len: 0,
        }
    }
}

impl PartialEq for ActiveStack {
    fn eq(&self, other: &Self) -> bool {
        self.as_slice() == other.as_slice()
    }
}

impl Eq for ActiveStack {}

impl ActiveStack {
    fn as_slice(&self) -> &[Exception] {
        &self.items[..self.len]
    }

    fn last(&self) -> Option<&Exception> {
        self.len.checked_sub(1).map(|i| &self.items[i])
    }

    fn len(&self) -> usize {
        self.len
    }

    fn push(&mut self, item: Exception) {
        if self.len < MAX_ACTIVE_DEPTH {
            self.items[self.len] = item;
            self.len += 1;
        }
    }

    fn pop(&mut self) {
        if self.len > 0 {
            self.len -= 1;
        }
    }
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
const ISRPENDING: u32 = 1 << 22;
const VECTPENDING: u32 = 0x1ff << 12;
const RETTOBASE: u32 = 1 << 11;
const VECTACTIVE: u32 = 0x1ff;

const PRIORITY_BITS: u8 = 0xf0;
const THREAD_PRIORITY: i16 = 256;

// PM0253 Rev 6 §2.3.7. Keep the model's BASEPRI threshold at the implemented byte resolution.
fn mask_priority(primask: bool, faultmask: bool, basepri: u8) -> i16 {
    let basepri = basepri & PRIORITY_BITS;
    if faultmask {
        -1
    } else if primask {
        0
    } else if basepri != 0 {
        i16::from(basepri)
    } else {
        THREAD_PRIORITY
    }
}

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
    Shpr(usize),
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
        0xe000_ed18..=0xe000_ed20 => Register::Shpr(((word - 0xe000_ed18) / 4) as usize),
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
            Exception::SysTick => self.system_priorities[2][3],
            Exception::PendSv => self.system_priorities[2][2],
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
            let active = bank.pending & bank.enable;
            if active == 0 {
                continue;
            }
            for irq in lines(index, active) {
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
        self.select_masked(primask, false, 0)
    }

    /// Select the highest-priority pending enabled handler allowed by the CPU masks and
    /// the active handlers, without committing entry.
    pub fn select_masked(&self, primask: bool, faultmask: bool, basepri: u8) -> Option<Exception> {
        if primask || faultmask {
            return None;
        }
        // Both mask and preemption comparisons are monotonic in the full priority.
        self.highest_pending()
            .filter(|&source| self.can_preempt(source, primask, faultmask, basepri))
    }

    fn group_priority(&self, priority: u8) -> i16 {
        let subpriority_bits = self.grouping + 1;
        (i16::from(priority) >> subpriority_bits) << subpriority_bits
    }

    fn active_priority(&self) -> i16 {
        self.stack
            .as_slice()
            .iter()
            .map(|&active| self.group_priority(self.priority(active)))
            .min()
            .unwrap_or(THREAD_PRIORITY)
    }

    /// The highest priority imposed by the active groups and CPU masks.
    ///
    /// Lower numbers have higher priority. FAULTMASK gives −1, PRIMASK gives 0, and
    /// unmasked Thread mode gives 256. Active group priority follows Arm DDI 0403E.e §B1.5.4.
    /// This model applies the nonzero BASEPRI threshold at four-bit resolution across all groups.
    pub fn effective_priority(&self, primask: bool, faultmask: bool, basepri: u8) -> i16 {
        self.active_priority()
            .min(mask_priority(primask, faultmask, basepri))
    }

    /// Whether a wired candidate passes the CPU masks and has strictly higher group priority
    /// than every active handler. Its pending and enable bits are irrelevant to this check.
    pub fn can_preempt(
        &self,
        candidate: Exception,
        primask: bool,
        faultmask: bool,
        basepri: u8,
    ) -> bool {
        if matches!(candidate, Exception::External(irq) if !wired(irq)) {
            return false;
        }
        let priority = self.priority(candidate);
        i16::from(priority) < mask_priority(primask, faultmask, basepri)
            && self.group_priority(priority) < self.active_priority()
    }

    /// The innermost handler, or [None] in Thread mode.
    pub fn active(&self) -> Option<Exception> {
        self.stack.last().copied()
    }

    /// Number of active handlers, including preempted handlers.
    pub fn active_depth(&self) -> usize {
        self.stack.len()
    }

    /// Commit a successful CPU entry, using the same PRIMASK supplied during selection.
    ///
    /// # Errors
    ///
    /// Rejects a stale, masked or out-of-order selection before changing state.
    pub fn accept(&mut self, exception: Exception, primask: bool) -> Result<(), RegisterError> {
        self.accept_masked(exception, primask, false, 0)
    }

    /// Commit a successful CPU entry, using the same masks supplied during selection.
    ///
    /// # Errors
    ///
    /// Rejects a stale, masked or out-of-order selection before changing state.
    pub fn accept_masked(
        &mut self,
        exception: Exception,
        primask: bool,
        faultmask: bool,
        basepri: u8,
    ) -> Result<(), RegisterError> {
        if self.select_masked(primask, faultmask, basepri) != Some(exception) {
            return Err(RegisterError::State);
        }
        self.enter(exception);
        Ok(())
    }

    fn enter(&mut self, exception: Exception) {
        match exception {
            Exception::External(irq) => {
                let bank = &mut self.banks[usize::from(irq / 32)];
                bank.pending &= !(1 << (irq % 32));
            }
            Exception::SysTick => self.system_pending &= !SYSTICK,
            Exception::PendSv => self.system_pending &= !PENDSV,
        }
        self.stack.push(exception);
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

    /// Complete the innermost handler, resample its line, and immediately enter any selected
    /// handler using the remaining active stack and the CPU's return masks (PM0253 §2.4.7).
    ///
    /// # Errors
    ///
    /// Rejects returns in Thread mode or from any other handler before changing state.
    pub fn tail_chain(
        &mut self,
        completed: Exception,
        primask: bool,
        faultmask: bool,
        basepri: u8,
    ) -> Result<Option<Exception>, RegisterError> {
        self.complete(completed)?;
        let next = self.select_masked(primask, faultmask, basepri);
        if let Some(exception) = next {
            self.enter(exception);
        }
        Ok(next)
    }

    fn active_bits(&self, bank: usize) -> u32 {
        let mut bits = 0;
        for &source in self.stack.as_slice() {
            if let Exception::External(irq) = source
                && usize::from(irq / 32) == bank
            {
                bits |= 1 << (irq % 32);
            }
        }
        bits
    }

    fn icsr(&self, faultmask: bool, basepri: u8) -> u32 {
        // PM0253 Rev 6 Table 53. VECTPENDING includes CPU masks except PRIMASK and
        // ignores active priority. RETTOBASE is set in Thread mode and the outermost handler.
        let threshold = mask_priority(false, faultmask, basepri);
        let pending = self
            .highest_pending()
            .filter(|&source| i16::from(self.priority(source)) < threshold)
            .map_or(0, Exception::number);
        let active = self.active().map_or(0, Exception::number);
        let any_irq = self.banks.iter().any(|bank| bank.pending != 0);
        self.system_pending
            | if any_irq { ISRPENDING } else { 0 }
            | (u32::from(pending) << 12)
            | if self.active_depth() < 2 {
                RETTOBASE
            } else {
                0
            }
            | u32::from(active)
    }

    /// Read a privileged register at an absolute address. Only priorities allow subword reads.
    /// ICSR uses clear BASEPRI and FAULTMASK values. See [Self::read_masked].
    ///
    /// # Errors
    ///
    /// Unsupported registers, widths, directions and misaligned transfers leave `dst` unchanged.
    pub fn read(&self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        self.read_masked(addr, dst, false, 0)
    }

    /// Read a privileged register with the CPU's FAULTMASK and BASEPRI values for ICSR.VECTPENDING.
    /// PM0253 Table 53 excludes PRIMASK from this field.
    ///
    /// # Errors
    ///
    /// Unsupported registers, widths, directions and misaligned transfers leave `dst` unchanged.
    pub fn read_masked(
        &self,
        addr: u32,
        dst: &mut [u8],
        faultmask: bool,
        basepri: u8,
    ) -> Result<(), RegisterError> {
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
            Register::Shpr(i) => u32::from_le_bytes(self.system_priorities[i]),
            Register::Stir => return Err(RegisterError::Access),
            Register::Icsr => self.icsr(faultmask, basepri),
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
        let implemented = PENDSV
            | PENDSV_CLEAR
            | SYSTICK
            | SYSTICK_CLEAR
            | ISRPENDING
            | VECTPENDING
            | RETTOBASE
            | VECTACTIVE;
        if set & clear != 0 || value & !implemented != 0 {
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
                    *byte = value & PRIORITY_BITS;
                }
            }
            Register::Shpr(i) => {
                // PM0253 Rev 6 §4.3.8, Tables 60–62.
                let reserved = [0xff00_0000, 0x00ff_ffff, 0x0000_ffff][i];
                if value & reserved != 0 {
                    return Err(RegisterError::Configuration);
                }
                for (byte, &value) in self.system_priorities[i][lane..].iter_mut().zip(src) {
                    *byte = value & PRIORITY_BITS;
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
