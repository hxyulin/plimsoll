//! STM32H723 peripherals. The caller selects the instance and supplies its clock and reset state.

mod gpio;

pub use gpio::{GpioError, GpioOutput};
