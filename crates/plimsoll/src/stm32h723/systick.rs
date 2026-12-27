//! PM0253 Rev 6 §§4.4.1–5, RM0468 Rev 3 Figure 49 and §19.1.1,
//! Arm DDI 0403E.e §B3.3. The STM32H723 supplies an external reference clock.

use super::RegisterError;

const CSR: u32 = 0xe000_e010;
const RVR: u32 = 0xe000_e014;
const CVR: u32 = 0xe000_e018;
const CALIB: u32 = 0xe000_e01c;

const ENABLE: u32 = 1;
const TICKINT: u32 = 1 << 1;
const CLKSOURCE: u32 = 1 << 2;
const COUNTFLAG: u32 = 1 << 16;
const CONTROL_BITS: u32 = ENABLE | TICKINT | CLKSOURCE;

/// Cortex-M7 system timer with the STM32H723 calibration value.
///
/// Reset leaves LOAD and VAL unknown. Initialize LOAD, clear VAL, then enable the
/// timer. The caller supplies privileged bus transactions and clocks and owns the
/// pending exception state.
///
/// ```
/// use plimsoll::stm32h723::{Exception, Nvic, RegisterError, SysTick};
///
/// let mut timer = SysTick::default();
/// let mut nvic = Nvic::default();
/// timer.write(0xe000_e014, &99_u32.to_le_bytes())?;
/// timer.write(0xe000_e018, &[0; 4])?;
/// timer.write(0xe000_e010, &7_u32.to_le_bytes())?;
/// if timer.advance(100, 0) {
///     nvic.pend(Exception::SysTick)?;
/// }
/// let mut ctrl = [0; 4];
/// timer.read(0xe000_e010, &mut ctrl)?;
/// assert_eq!(u32::from_le_bytes(ctrl), 0x1_0007);
/// assert_eq!(nvic.select(false), Some(Exception::SysTick));
/// # Ok::<(), RegisterError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SysTick {
    control: u32,
    reload: Option<u32>,
    current: Option<u32>,
}

impl Default for SysTick {
    fn default() -> Self {
        Self {
            control: CLKSOURCE,
            reload: None,
            current: None,
        }
    }
}

impl SysTick {
    /// Read one aligned little-endian word at an absolute address.
    /// A software read of CTRL returns and clears COUNTFLAG.
    ///
    /// # Errors
    ///
    /// Unsupported transfers return [`RegisterError::Access`]. Reading a counter
    /// register whose reset value is unknown returns [`RegisterError::State`].
    pub fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        if dst.len() != 4 {
            return Err(RegisterError::Access);
        }
        let value = match addr {
            CSR => {
                let status = self.control;
                self.control &= !COUNTFLAG;
                status
            }
            RVR => self.reload.ok_or(RegisterError::State)?,
            CVR => self.current.ok_or(RegisterError::State)?,
            CALIB => 0x3e8, // RM0468 §19.1.1 overrides the generic PM0253 calibration.
            _ => return Err(RegisterError::Access),
        };
        dst.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    /// Write one aligned little-endian word at an absolute address.
    /// Any VAL write clears the count and COUNTFLAG without requesting an interrupt.
    ///
    /// # Errors
    ///
    /// Rejects unsupported transfers, reserved CTRL or LOAD bits, and enabling
    /// with an unknown counter or reload value. Rejection leaves the timer unchanged.
    pub fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), RegisterError> {
        let value = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
        match addr {
            CSR => {
                if value & !(CONTROL_BITS | COUNTFLAG) != 0 {
                    return Err(RegisterError::Configuration);
                }
                if value & ENABLE != 0 && (self.reload.is_none() || self.current.is_none()) {
                    return Err(RegisterError::State);
                }
                self.control = (self.control & COUNTFLAG) | (value & CONTROL_BITS);
            }
            RVR if value > 0xff_ffff => return Err(RegisterError::Configuration),
            RVR => self.reload = Some(value),
            CVR => {
                self.current = Some(0);
                self.control &= !COUNTFLAG;
            }
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    /// Supply processor and external reference clock edges for the same interval.
    ///
    /// CLKSOURCE selects the processor clock when set, the divided reference otherwise.
    /// Exclude clocks stopped by sleep or debug. Split intervals at register accesses
    /// and interrupt service boundaries. The result indicates at least one request
    /// to pend exception 15 during this interval, independent of earlier COUNTFLAG.
    #[must_use]
    pub fn advance(&mut self, processor_cycles: u64, reference_cycles: u64) -> bool {
        let (Some(reload), Some(current)) = (self.reload, &mut self.current) else {
            return false;
        };
        if self.control & ENABLE == 0 {
            return false;
        }
        let cycles = if self.control & CLKSOURCE != 0 {
            processor_cycles
        } else {
            reference_cycles
        };
        // A live LOAD write can leave the count larger than the new reload. Finish
        // that countdown before reducing any remaining clocks modulo the new period.
        let Some(remaining) = cycles.checked_sub(u64::from(*current)) else {
            *current -= cycles as u32;
            return false;
        };
        let period = u64::from(reload) + 1;
        let counted_to_zero = *current != 0 || (reload != 0 && remaining >= period);
        let phase = remaining % period;
        *current = if phase == 0 {
            0
        } else {
            (period - phase) as u32
        };
        if counted_to_zero {
            self.control |= COUNTFLAG;
        }
        counted_to_zero && self.control & TICKINT != 0
    }
}
