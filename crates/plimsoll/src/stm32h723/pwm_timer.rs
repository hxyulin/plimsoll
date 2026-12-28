//! STM32H723 edge-aligned PWM. RM0468 Rev 3 §§43.3.11, 43.4, 44.3.9, 44.4, 45.3.9 and 45.4.

use super::RegisterError;

const CEN: u32 = 1;
const UDIS: u32 = 2;
const URS: u32 = 4;
const ARPE: u32 = 128;
const CCDS: u32 = 8;
const UDE: u32 = 256;
const MOE: u32 = 1 << 15;

/// Selects the available channels, counter width and output controls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PwmTimerKind {
    /// Advanced timer with a 16-bit counter and a main output gate.
    Tim1,
    /// Four channels with a 16-bit counter.
    Tim3,
    /// Four channels with a 32-bit counter.
    Tim5,
    /// Two channels with a 16-bit counter and no DMA requests.
    Tim12,
}

impl PwmTimerKind {
    fn max(self) -> u32 {
        if self == Self::Tim5 { u32::MAX } else { 0xffff }
    }

    fn channels(self) -> usize {
        if self == Self::Tim12 { 2 } else { 4 }
    }
}

/// Observations accumulated between calls to [PwmTimer::advance_clocks].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PwmEvents {
    /// Update events, including software updates even with URS set.
    pub updates: u64,
    /// Requests on the update DMA line.
    pub update_dma: u64,
    /// Requests on each channel DMA line, starting with CC1.
    pub channel_dma: [u64; 4],
}

/// One channel's active waveform before GPIO routing. Timing excludes pending preloads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PwmOutput {
    /// Kernel clocks per period, before prescaling.
    pub period_clocks: u64,
    /// Kernel clocks at logic high per period, including polarity inversion.
    pub high_clocks: u64,
    /// Instantaneous logic level after polarity inversion. Meaningful only when enabled.
    pub active_level: bool,
    /// PWM mode, counter and all required output gates are enabled.
    pub enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Settings {
    psc: u32,
    arr: u32,
    ccr: [u32; 4],
}

/// Continuous up-counter with PWM modes 1 and 2. Use timer-relative byte offsets.
/// The caller supplies kernel clocks, consumes DMA requests and routes output pins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PwmTimer {
    kind: PwmTimerKind,
    cr1: u32,
    cr2: u32,
    dier: u32,
    sr: u32,
    ccmr: [u32; 2],
    ccer: u32,
    bdtr: u32,
    cnt: u32,
    phase: u32,
    active: Settings,
    preload: Settings,
    last_matches: u32,
    events: PwmEvents,
}

impl PwmTimer {
    /// Construct a stopped timer with ARR at the counter maximum.
    pub fn new(kind: PwmTimerKind) -> Self {
        let settings = Settings {
            psc: 0,
            arr: kind.max(),
            ccr: [0; 4],
        };
        Self {
            kind,
            cr1: 0,
            cr2: 0,
            dier: 0,
            sr: 0,
            ccmr: [0; 2],
            ccer: 0,
            bdtr: 0,
            cnt: 0,
            phase: 0,
            active: settings,
            preload: settings,
            last_matches: 0,
            events: PwmEvents::default(),
        }
    }

    fn mode(&self, i: usize) -> u32 {
        (self.ccmr[i / 2] >> (8 * (i % 2))) & 0xff
    }

    /// Inspect the active waveform and output gate for a one-based channel.
    /// Callers routing alternate-function pads use the instantaneous level only while enabled.
    pub fn channel_output(&self, channel: u8) -> Result<PwmOutput, RegisterError> {
        if !(1..=self.kind.channels() as u8).contains(&channel) {
            return Err(RegisterError::Configuration);
        }
        let i = usize::from(channel - 1);
        let mode = self.mode(i) >> 4;
        let gates = self.ccer >> (4 * i);
        let invert = (mode == 7) ^ (gates & 2 != 0);
        let ticks = u64::from(self.active.arr) + 1;
        let compare = self.active.ccr[i];
        let high = u64::from(compare).min(ticks);
        let divider = u64::from(self.active.psc) + 1;
        Ok(PwmOutput {
            period_clocks: ticks * divider,
            high_clocks: (if invert { ticks - high } else { high }) * divider,
            active_level: (self.cnt < compare) ^ invert,
            enabled: self.cr1 & CEN != 0
                && self.active.arr != 0
                && mode != 0
                && gates & 1 != 0
                && (self.kind != PwmTimerKind::Tim1 || self.bdtr & MOE != 0),
        })
    }

    /// Whether any latched update or compare has its interrupt enabled.
    pub fn interrupt_pending(&self) -> bool {
        self.sr & self.dier != 0
    }

    fn compare_index(&self, offset: u32) -> Result<usize, RegisterError> {
        let i = ((offset - 0x34) / 4) as usize;
        if i >= self.kind.channels() || !offset.is_multiple_of(4) {
            return Err(RegisterError::Access);
        }
        Ok(i)
    }

    /// Read a word, returning preloads for buffered registers. EGR is write-only.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.cr1,
            4 => self.cr2,
            0x0c => self.dier,
            0x10 => self.sr,
            0x18 => self.ccmr[0],
            0x1c if self.kind.channels() == 4 => self.ccmr[1],
            0x20 => self.ccer,
            0x24 => self.cnt,
            0x28 => self.preload.psc,
            0x2c => self.preload.arr,
            0x34..=0x40 => self.preload.ccr[self.compare_index(offset)?],
            0x44 if self.kind == PwmTimerKind::Tim1 => self.bdtr,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Read a low halfword or either lane of TIM5 CNT, ARR and CCR registers.
    pub fn read16(&self, offset: u32) -> Result<u16, RegisterError> {
        if self.upper_lane(offset) {
            return Ok((self.read32(offset - 2)? >> 16) as u16);
        }
        Ok(self.read32(offset)? as u16)
    }

    fn upper_lane(&self, offset: u32) -> bool {
        self.kind == PwmTimerKind::Tim5 && matches!(offset, 0x26 | 0x2e | 0x36 | 0x3a | 0x3e | 0x42)
    }

    /// Write a halfword, preserving the other lane of a 32-bit counter or compare.
    pub fn write16(&mut self, offset: u32, value: u16) -> Result<(), RegisterError> {
        let value = u32::from(value);
        if self.upper_lane(offset) {
            let low = self.read32(offset - 2)? & 0xffff;
            self.write32(offset - 2, low | value << 16)
        } else if self.upper_lane(offset.wrapping_add(2)) {
            self.write32(offset, self.read32(offset)? & 0xffff_0000 | value)
        } else {
            self.write32(offset, value)
        }
    }

    /// Write a word. Reject unsupported fields and configurations before mutation.
    /// Keep CNT within active ARR and transfer pending values before disabling buffering.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let short = self.kind == PwmTimerKind::Tim12;
        let mask = match offset {
            0 => CEN | UDIS | URS | ARPE,
            4 => {
                if short {
                    0
                } else {
                    CCDS
                }
            }
            0x0c => {
                if short {
                    7
                } else {
                    0x1f1f
                }
            }
            0x10 => {
                if short {
                    7
                } else {
                    0x1f
                }
            }
            0x14 => 1,
            0x18 => 0x7878,
            // RM0468 Rev 3 §45.4: TIM12 has no channels 3/4. Allow clearing this slot.
            0x1c => {
                if short {
                    0
                } else {
                    0x7878
                }
            }
            0x20 => {
                if short {
                    0x33
                } else {
                    0x3333
                }
            }
            0x24 | 0x2c => self.kind.max(),
            0x28 => 0xffff,
            0x34..=0x40 => {
                self.compare_index(offset)?;
                self.kind.max()
            }
            0x44 if self.kind == PwmTimerKind::Tim1 => MOE,
            _ => return Err(RegisterError::Access),
        };
        if value & !mask != 0 {
            return Err(RegisterError::Configuration);
        }
        match offset {
            0 => {
                if value & ARPE == 0 && self.active.arr != self.preload.arr {
                    return Err(RegisterError::State);
                }
                self.cr1 = value;
            }
            4 => self.cr2 = value,
            0x0c => self.dier = value,
            0x10 => self.sr &= value,
            0x14 => {
                if value != 0 {
                    self.cnt = 0;
                    self.phase = 0;
                    self.last_matches = 0;
                    self.update(1, true);
                }
            }
            0x18 | 0x1c => {
                let bank = ((offset - 0x18) / 4) as usize;
                for lane in 0..2 {
                    let mode = value >> (8 * lane) & 0xff;
                    let i = 2 * bank + lane;
                    if !matches!(mode >> 4, 0 | 6 | 7) {
                        return Err(RegisterError::Configuration);
                    }
                    if mode & 8 == 0 && self.active.ccr[i] != self.preload.ccr[i] {
                        return Err(RegisterError::State);
                    }
                }
                self.ccmr[bank] = value;
            }
            0x20 => self.ccer = value,
            0x24 if value > self.active.arr => return Err(RegisterError::State),
            0x24 => {
                self.cnt = value;
                self.last_matches = 0;
            }
            0x28 => self.preload.psc = value,
            0x2c => {
                if self.cr1 & ARPE == 0 {
                    if value < self.cnt {
                        return Err(RegisterError::State);
                    }
                    self.active.arr = value;
                }
                self.preload.arr = value;
            }
            0x34..=0x40 => {
                let i = self.compare_index(offset)?;
                if self.mode(i) & 8 == 0 {
                    self.active.ccr[i] = value;
                }
                self.preload.ccr[i] = value;
            }
            0x44 => self.bdtr = value,
            _ => unreachable!(),
        }
        Ok(())
    }

    fn update(&mut self, count: u64, software: bool) {
        if self.cr1 & UDIS != 0 || count == 0 {
            return;
        }
        self.active = self.preload;
        self.events.updates += count;
        if software && self.cr1 & URS != 0 {
            return;
        }
        self.sr |= 1;
        if self.dier & UDE != 0 {
            self.events.update_dma += count;
        }
        if self.cr2 & CCDS != 0 {
            for i in 0..self.kind.channels() {
                self.dma(i, count);
            }
        }
    }

    fn dma(&mut self, i: usize, count: u64) {
        if self.dier & (0x200 << i) != 0 {
            self.events.channel_dma[i] += count;
        }
    }

    fn compare(&mut self, i: usize, count: u64) {
        if count != 0 {
            self.sr |= 2 << i;
            if self.cr2 & CCDS == 0 {
                self.dma(i, count);
            }
        }
    }

    /// Advance by kernel clocks and drain event counts, including any preceding UG.
    /// Supply zero to observe software events alone. Split batches at DMA service points.
    pub fn advance_clocks(&mut self, clocks: u32) -> PwmEvents {
        if self.cr1 & CEN != 0 && self.active.arr != 0 {
            self.advance(u64::from(clocks) + u64::from(self.phase));
        }
        core::mem::take(&mut self.events)
    }

    fn advance(&mut self, clocks: u64) {
        let divider = u64::from(self.active.psc) + 1;
        let to_wrap = (u64::from(self.active.arr - self.cnt) + 1) * divider;
        if clocks < to_wrap {
            self.phase = (clocks % divider) as u32;
            self.partial_period(self.cnt + (clocks / divider) as u32);
            return;
        }

        // Only the first overflow can change the active settings during a batch.
        self.partial_period(self.active.arr);
        let old = self.active;
        self.update(1, false);
        for i in 0..self.kind.channels() {
            // ES0491 Rev 9 §2.14.2 suppresses a zero match immediately after an ARR match.
            let zero = self.active.ccr[i] == 0 && self.last_matches & (1 << i) == 0;
            self.compare(i, u64::from(zero || old.ccr[i] > old.arr));
        }
        self.cnt = 0;
        self.last_matches = 0;
        self.phase = 0;
        if self.active.arr == 0 {
            return;
        }
        let remaining = clocks - to_wrap;
        let divider = u64::from(self.active.psc) + 1;
        let period = u64::from(self.active.arr) + 1;
        let ticks = remaining / divider;
        self.phase = (remaining % divider) as u32;
        self.update(ticks / period, false);
        for i in 0..self.kind.channels() {
            self.compare(i, ticks / period);
        }
        self.partial_period((ticks % period) as u32);
    }

    fn partial_period(&mut self, end: u32) {
        if end == self.cnt {
            return;
        }
        self.last_matches = 0;
        for i in 0..self.kind.channels() {
            let target = self.active.ccr[i];
            if self.cnt < target && target <= end {
                self.compare(i, 1);
                if target == end {
                    self.last_matches |= 1 << i;
                }
            }
        }
        self.cnt = end;
    }
}
