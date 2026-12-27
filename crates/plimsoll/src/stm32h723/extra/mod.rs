//! STM32H723 camera, ADC3, watchdog, checksum, basic DMA and calendar models.
//!
//! Use peripheral-relative byte offsets except for [Bdma], which spans two bus regions.
//! IRQ numbers follow RM0468 Rev 3 Table 140. The caller supplies clocks and routes interrupts.

mod adc3;
mod bdma;
mod crc;
mod dcmi;
mod rtc;
mod wwdg;

pub use adc3::Adc3;
pub use bdma::Bdma;
pub use crc::CrcUnit;
pub use dcmi::Dcmi;
pub use rtc::RtcCalendar;
pub use wwdg::Wwdg1;

use super::RegisterError;
