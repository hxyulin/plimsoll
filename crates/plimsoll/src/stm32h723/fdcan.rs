//! RM0468 Rev 3 §§61.4.1 and 61.5.6–7, 13, 15. Bosch M_CAN AN004 v1.0 §2.

use super::RegisterError;

const STATE_CHANGES: u32 = 7 << 23; // EP, EW, BO
const PEA: u32 = 1 << 27;

/// Digital bus level at the nominal CAN sample point.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CanLevel {
    /// A logical zero breaks an incomplete bus-idle sequence.
    Dominant,
    /// Eleven consecutive logical ones form one bus-idle sequence.
    Recessive,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Phase {
    Init,
    Integrating,
    Idle,
    BusOff,
    Recovering,
    Hold,
}

/// FDCAN initialization and bus-off recovery at nominal bit resolution.
///
/// This model consumes already sampled bus levels. It excludes arbitration, message
/// RAM, receive errors, clock-domain delays and transmission itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FdcanRecovery {
    phase: Phase,
    configuration: bool,
    timing: u32,
    groups_left: u32,
    run: u32,
    last_error: u32,
    flags: u32,
}

impl Default for FdcanRecovery {
    fn default() -> Self {
        Self {
            phase: Phase::Init,
            configuration: false,
            timing: 0x0600_0a03,
            groups_left: 0,
            run: 0,
            last_error: 7,
            flags: 0,
        }
    }
}

impl FdcanRecovery {
    /// Number of kernel clock periods per nominal bit, before any resynchronization.
    pub fn nominal_bit_clocks(&self) -> u32 {
        let prescaler = (self.timing >> 16 & 511) + 1;
        let quanta = 3 + (self.timing >> 8 & 255) + (self.timing & 127);
        prescaler * quanta
    }

    /// Whether initialization or recovery still prevents transmission. Arbitration
    /// and bus availability must be checked separately.
    pub fn tx_inhibited(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// Read CCCR, NBTP, PSR or IR. Reading PSR resets LEC to `NoChange`.
    ///
    /// # Errors
    ///
    /// Returns [`RegisterError::Access`] for any other offset.
    pub fn read32(&mut self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0x18 => u32::from(self.init()) | u32::from(self.configuration) << 1,
            0x1c => self.timing,
            0x44 => {
                let state = match self.phase {
                    Phase::Init | Phase::Integrating => 0,
                    Phase::BusOff | Phase::Recovering => 0xe0, // BO, EW, EP, ACT = synchronizing
                    Phase::Idle | Phase::Hold => 8,            // ACT = idle
                };
                0x700 | state | core::mem::replace(&mut self.last_error, 7)
            }
            0x50 => self.flags,
            _ => return Err(RegisterError::Access),
        })
    }

    fn init(&self) -> bool {
        matches!(self.phase, Phase::Init | Phase::BusOff)
    }

    /// Write CCCR.INIT/CCE, NBTP or write-one-to-clear interrupt flags.
    ///
    /// # Errors
    ///
    /// Rejects unsupported modes and timings, protected writes and returning to INIT
    /// during recovery. No failed write changes state.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0x18 => {
                // ES0491 Rev 9 §2.22. No EFBI, DAR or mixed buffer configuration.
                if value & !3 != 0 {
                    return Err(RegisterError::Configuration);
                }
                if value & 2 != 0 && !self.init() {
                    return Err(RegisterError::State);
                }
                if value & 1 != 0 {
                    if matches!(self.phase, Phase::Recovering | Phase::Hold) {
                        return Err(RegisterError::State);
                    }
                    if !self.init() {
                        self.phase = Phase::Init;
                    }
                    self.configuration = value & 2 != 0;
                } else if self.init() {
                    self.configuration = false;
                    self.run = 0;
                    (self.phase, self.groups_left) = if self.phase == Phase::BusOff {
                        (Phase::Recovering, 129)
                    } else {
                        (Phase::Integrating, 1)
                    };
                }
            }
            0x1c => {
                if !self.configuration {
                    return Err(RegisterError::State);
                }
                let seg2 = value & 127;
                let quanta = 3 + (value >> 8 & 255) + seg2;
                if value & 128 != 0 || !(4..=81).contains(&quanta) || value >> 25 > seg2 {
                    return Err(RegisterError::Configuration);
                }
                self.timing = value;
            }
            0x50 => self.flags &= !value,
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    /// Inject an uninterrupted burst of nominal bit-zero transmit errors that drives
    /// an idle controller through warning and error passive to bus-off. The stimulus
    /// supplies the entire failure history. Individual attempts and TEC are outside scope.
    ///
    /// # Errors
    ///
    /// Returns [`RegisterError::State`] unless the controller is ready for transmission.
    pub fn inject_bus_off(&mut self) -> Result<(), RegisterError> {
        if self.tx_inhibited() {
            return Err(RegisterError::State);
        }
        self.phase = Phase::BusOff;
        self.flags |= PEA | STATE_CHANGES;
        self.last_error = 5;
        Ok(())
    }

    /// Supply a run of consecutive nominal samples at one bus level. During INIT
    /// the controller ignores samples. Zero-length intervals have no effect.
    pub fn observe_bits(&mut self, level: CanLevel, bits: u32) {
        if bits == 0 {
            return;
        }
        match self.phase {
            Phase::BusOff | Phase::Init | Phase::Idle => return,
            Phase::Hold => {
                self.phase = Phase::Idle;
                return;
            }
            Phase::Integrating | Phase::Recovering => {}
        }
        if level == CanLevel::Dominant {
            self.run = 0;
            return;
        }
        // Only the first bit beyond recovery matters. Apply the bound to the whole
        // interval, including the partial group carried from an earlier call.
        let total = self.run.saturating_add(bits).min(self.groups_left * 11 + 1);
        let groups = total / 11;
        self.run = total % 11;
        self.groups_left -= groups;
        if groups != 0 && self.phase == Phase::Recovering {
            self.last_error = 5;
            self.flags |= PEA;
        }
        if self.groups_left == 0 {
            self.phase = if self.phase == Phase::Recovering {
                self.flags |= STATE_CHANGES;
                if self.run == 0 {
                    Phase::Hold
                } else {
                    Phase::Idle
                }
            } else {
                Phase::Idle
            };
        }
    }
}

#[path = "fdcan_messages.rs"]
mod messages;
pub use messages::{CanFrame, Fdcan1};
