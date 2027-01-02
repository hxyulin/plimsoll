//! Digital pads and latches. RM0468 Rev 3 §§11.3–4, 20.5 and Table 90.
use super::{Exti, RegisterError};
use RegisterError::{Access, Configuration, State};

/// Resolved pad before the digital input buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PinLevel {
    /// A zero, including a weak pull-down.
    Low,
    /// A one, including a weak pull-up.
    High,
    /// No connected driver or pull.
    Floating,
    /// Strong drivers disagree. IDR sampling fails.
    Contention,
}

#[derive(Debug, Clone, Default)]
struct Port {
    mode: u32,
    kind: u16,
    speed: u32,
    pull: u32,
    latch: u16,
    af: [u32; 2],
    external: [Option<bool>; 16],
    alternate: [[Option<bool>; 16]; 16],
}

impl Port {
    fn reset(&mut self, index: usize) {
        (self.mode, self.speed, self.pull) = match index {
            0 => (0xabff_ffff, 0x0c00_0000, 0x6400_0000),
            1 => (0xffff_febf, 0xc0, 0x100),
            _ => (u32::MAX, 0, 0),
        };
        self.kind = 0;
        self.latch = 0;
        self.af = [0; 2];
    }

    fn mode(&self, pin: usize) -> u32 {
        self.mode >> (pin * 2) & 3
    }

    fn af(&self, pin: usize) -> usize {
        (self.af[pin / 8] >> (4 * (pin % 8)) & 15) as usize
    }

    fn level(&self, pin: usize) -> PinLevel {
        let bit = 1 << pin;
        let mode = self.mode(pin);
        let output = match mode {
            1 => Some(self.latch & bit != 0),
            2 => self.alternate[pin][self.af(pin)],
            _ => None,
        }
        .filter(|&high| !high || self.kind & bit == 0);
        match (output, self.external[pin]) {
            (Some(a), Some(b)) if a != b => PinLevel::Contention,
            (Some(true), _) | (_, Some(true)) => PinLevel::High,
            (Some(false), _) | (_, Some(false)) => PinLevel::Low,
            _ if mode == 3 => PinLevel::Floating,
            _ => match self.pull >> (pin * 2) & 3 {
                1 => PinLevel::High,
                2 => PinLevel::Low,
                _ => PinLevel::Floating,
            },
        }
    }

    fn sample(&self, pin: usize) -> Result<bool, RegisterError> {
        match self.level(pin) {
            PinLevel::Contention => Err(State),
            PinLevel::High => Ok(self.mode(pin) != 3),
            _ => Ok(false),
        }
    }
}

/// GPIOA through GPIOH. The SoC supplies the AHB4 gates and reset inputs.
#[derive(Debug, Clone)]
pub struct GpioBanks {
    ports: [Port; 8],
    /// GPIO input history, routing, masks and pending edges.
    pub exti: Exti,
}

impl Default for GpioBanks {
    fn default() -> Self {
        let mut gpio = Self {
            ports: Default::default(),
            exti: Exti::default(),
        };
        gpio.reset(255);
        gpio
    }
}

fn decode(addr: u32) -> Result<(usize, u32), RegisterError> {
    if !(0x5802_0000..0x5802_2000).contains(&addr) {
        return Err(Access);
    }
    Ok(((addr >> 10 & 7) as usize, addr & 1023))
}

impl GpioBanks {
    /// Reset every GPIO port whose bit in `mask` (AHB4RSTR bits 0–7) is set.
    pub fn reset(&mut self, mask: u32) {
        for i in 0..8 {
            if mask & (1 << i) != 0 {
                self.ports[i].reset(i);
                self.sample_port(i);
            }
        }
    }

    pub(super) fn copy_external(&mut self, previous: &Self) {
        for i in 0..8 {
            self.ports[i].external = previous.ports[i].external;
            self.sample_port(i);
        }
    }

    fn sample_port(&mut self, i: usize) {
        for pin in 0..16 {
            if let Ok(high) = self.ports[i].sample(pin) {
                self.exti
                    .set_pin_level(i as u8, pin as u8, high)
                    .expect("valid GPIO A-H pin");
            }
        }
    }

    /// Read one absolute word. Analog and floating inputs sample low.
    /// A contended input makes the entire IDR read fail.
    pub fn read32(&self, addr: u32) -> Result<u32, RegisterError> {
        let (i, offset) = decode(addr)?;
        let p = &self.ports[i];
        Ok(match offset {
            0 => p.mode,
            4 => p.kind.into(),
            8 => p.speed,
            12 => p.pull,
            16 => (0..16).try_fold(0, |word, pin| {
                p.sample(pin).map(|high| word | u32::from(high) << pin)
            })?,
            20 => p.latch.into(),
            24 => 0,
            32 => p.af[0],
            36 => p.af[1],
            _ => return Err(Access),
        })
    }

    /// Update one register and propagate the resulting digital edges to EXTI.
    /// Reject unknown offsets and reserved pulls before changing any pin.
    pub fn write32(&mut self, addr: u32, value: u32) -> Result<(), RegisterError> {
        let (i, offset) = decode(addr)?;
        let p = &mut self.ports[i];
        match offset {
            0 => p.mode = value,
            4 => p.kind = value.try_into().map_err(|_| Configuration)?,
            8 => p.speed = value,
            12 if value & (value >> 1) & 0x5555_5555 != 0 => return Err(Configuration),
            12 => p.pull = value,
            20 => p.latch = value.try_into().map_err(|_| Configuration)?,
            24 => p.latch = (p.latch & !(value >> 16) as u16) | value as u16,
            32 => p.af[0] = value,
            36 => p.af[1] = value,
            _ => return Err(Access),
        }
        self.sample_port(i);
        Ok(())
    }

    /// Resolve a pad with zero-based port and pin numbers. Reject invalid coordinates.
    pub fn level(&self, port: u8, pin: u8) -> Result<PinLevel, RegisterError> {
        if port >= 8 || pin >= 16 {
            return Err(Configuration);
        }
        Ok(self.ports[port as usize].level(pin.into()))
    }

    /// Test MODER and AFR selection. Invalid coordinates are never routed.
    pub fn is_routed(&self, port: u8, pin: u8, af: u8) -> bool {
        let pin = usize::from(pin);
        pin < 16
            && self
                .ports
                .get(port as usize)
                .is_some_and(|p| p.mode(pin) == 2 && p.af(pin) == usize::from(af))
    }

    /// Connect a strong external driver or disconnect it with None. Reject invalid pins.
    pub fn set_external(
        &mut self,
        port: u8,
        pin: u8,
        drive: Option<bool>,
    ) -> Result<(), RegisterError> {
        let i = usize::from(port);
        *self
            .ports
            .get_mut(i)
            .and_then(|p| p.external.get_mut(pin as usize))
            .ok_or(Configuration)? = drive;
        self.sample_port(i);
        Ok(())
    }

    /// Supply a peripheral driver before AF selection. Reject invalid coordinates.
    pub fn set_alternate(
        &mut self,
        port: u8,
        pin: u8,
        af: u8,
        drive: Option<bool>,
    ) -> Result<(), RegisterError> {
        let i = usize::from(port);
        let slot = self
            .ports
            .get_mut(i)
            .and_then(|p| p.alternate.get_mut(pin as usize))
            .and_then(|functions| functions.get_mut(af as usize))
            .ok_or(Configuration)?;
        if *slot != drive {
            *slot = drive;
            self.sample_port(i);
        }
        Ok(())
    }
}
