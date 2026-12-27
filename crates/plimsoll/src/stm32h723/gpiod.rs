//! STM32H723 GPIOD and its RCC controls. ST RM0468 Rev 3 Table 7, §§8.5.10,
//! 8.7.1, 8.7.30, 8.7.42, 11.3 and 11.4.1–4, 6–7, 9–10.

use super::{GpioOutput, RegisterError, gpio};

const GPIOD: u32 = 0x5802_0c00;
const AHB4RSTR: u32 = 0x5802_4488;
const AHB4ENR: u32 = 0x5802_44e0;
const C1_AHB4ENR: u32 = 0x5802_4540;
const PORT_D: u32 = 1 << 3;

const MODER: usize = 0;
const OTYPER: usize = 1;
const OSPEEDR: usize = 2;
const PUPDR: usize = 3;
const AFRL: usize = 4;
const AFRH: usize = 5;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Port {
    config: [u32; 6],
    output: GpioOutput,
}

impl Default for Port {
    fn default() -> Self {
        Self {
            config: [u32::MAX, 0, 0, 0, 0, 0],
            output: GpioOutput::default(),
        }
    }
}

enum Register {
    Enable,
    Reset,
    Config(usize),
    Output(u32),
}

fn decode(addr: u32, len: usize) -> Result<(Register, usize), RegisterError> {
    let (word, lane) = gpio::decode(addr, len).map_err(|_| RegisterError::Access)?;
    let register = match word {
        AHB4ENR | C1_AHB4ENR if len == 4 => Register::Enable,
        AHB4RSTR if len == 4 => Register::Reset,
        _ => match word.checked_sub(GPIOD).ok_or(RegisterError::Access)? {
            0x00 => Register::Config(MODER),
            0x04 => Register::Config(OTYPER),
            0x08 => Register::Config(OSPEEDR),
            0x0c => Register::Config(PUPDR),
            0x14 | 0x18 => Register::Output(addr - GPIOD),
            0x20 => Register::Config(AFRL),
            0x24 => Register::Config(AFRH),
            _ => return Err(RegisterError::Access),
        },
    };
    Ok((register, lane))
}

fn rcc_control(src: &[u8]) -> Result<bool, RegisterError> {
    match u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?) {
        0 => Ok(false),
        PORT_D => Ok(true),
        _ => Err(RegisterError::Configuration),
    }
}

/// State of the digital GPIO output transistors, before pulls and external circuitry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GpioDrive {
    /// The buffer drives low.
    Low,
    /// The push-pull buffer drives high.
    High,
    /// Both transistors are off.
    Released,
}

/// Port D with its AHB4 clock gate and peripheral reset, starting in the reset configuration.
///
/// Use absolute byte addresses. The D3 domain must already be running. Each transaction
/// is complete at the bus interface. Only [explicit time](Self::advance_ahb_clocks) advances
/// the gate. This model excludes accesses while reset is asserted.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Gpiod {
    enabled: bool,
    startup_periods: u32,
    reset: bool,
    port: Port,
}

impl Gpiod {
    /// Supply AHB4 periods. This scenario takes the maximum two periods to start the
    /// peripheral clock and stops it immediately on disable (RM0468 §8.5.10).
    pub fn advance_ahb_clocks(&mut self, clocks: u32) {
        self.startup_periods = self.startup_periods.saturating_sub(clocks);
    }

    /// Read a naturally aligned little-endian transfer. RCC accepts words only.
    ///
    /// # Errors
    ///
    /// An unsupported transfer returns [`RegisterError::Access`]. A port read in reset
    /// or with no active clock returns [`RegisterError::State`] and leaves `dst` unchanged.
    /// This flags invalid read data to the caller without predicting a CPU fault.
    pub fn read(&self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        let (register, lane) = decode(addr, dst.len())?;
        let word = match register {
            Register::Enable => u32::from(self.enabled) * PORT_D,
            Register::Reset => u32::from(self.reset) * PORT_D,
            _ if self.reset || !self.enabled || self.startup_periods != 0 => {
                return Err(RegisterError::State);
            }
            Register::Config(index) => self.port.config[index],
            Register::Output(offset) => {
                return self
                    .port
                    .output
                    .read(offset, dst)
                    .map_err(|_| RegisterError::Access);
            }
        };
        dst.copy_from_slice(&word.to_le_bytes()[lane..lane + dst.len()]);
        Ok(())
    }

    /// Apply a little-endian transfer. A port write with no active clock has no effect.
    /// Asserting GPIODRST restores all port registers and leaves the clock gate alone.
    ///
    /// # Errors
    ///
    /// Rejects unsupported transfers, port accesses during reset and active writes of
    /// reserved settings or other RCC bits. On error the entire device is unchanged.
    pub fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), RegisterError> {
        let (register, lane) = decode(addr, src.len())?;
        match register {
            Register::Enable => {
                let enabled = rcc_control(src)?;
                if self.enabled != enabled {
                    self.enabled = enabled;
                    self.startup_periods = if enabled { 2 } else { 0 };
                }
            }
            Register::Reset => {
                self.reset = rcc_control(src)?;
                if self.reset {
                    self.port = Port::default();
                }
            }
            _ if self.reset => return Err(RegisterError::State),
            _ if !self.enabled || self.startup_periods != 0 => return Ok(()),
            Register::Config(index) => {
                let mut bytes = self.port.config[index].to_le_bytes();
                bytes[lane..lane + src.len()].copy_from_slice(src);
                let word = u32::from_le_bytes(bytes);
                if (index == OTYPER && word > 0xffff)
                    || (index == PUPDR && word & (word >> 1) & 0x5555_5555 != 0)
                {
                    return Err(RegisterError::Configuration);
                }
                self.port.config[index] = word;
            }
            Register::Output(offset) => self
                .port
                .output
                .write(offset, src)
                .map_err(|_| RegisterError::Configuration)?,
        }
        Ok(())
    }

    /// Observe the retained GPIO output driver for PD0 through PD15 (RM0468 §§11.3.9–10,
    /// 11.3.12–13). A preloaded latch only drives the pad in output mode.
    ///
    /// # Errors
    ///
    /// Returns [`RegisterError::Access`] for an invalid pin and [`RegisterError::State`]
    /// when the pin belongs to an alternate function whose driver is outside this model.
    pub fn drive(&self, pin: u8) -> Result<GpioDrive, RegisterError> {
        if pin >= 16 {
            return Err(RegisterError::Access);
        }
        let bit = 1_u32 << pin;
        match (self.port.config[MODER] >> (2 * pin)) & 3 {
            0 | 3 => Ok(GpioDrive::Released),
            1 if u32::from(self.port.output.latch) & bit == 0 => Ok(GpioDrive::Low),
            1 if self.port.config[OTYPER] & bit != 0 => Ok(GpioDrive::Released),
            1 => Ok(GpioDrive::High),
            _ => Err(RegisterError::State),
        }
    }
}
