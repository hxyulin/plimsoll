//! STM32H723 peripherals. Each model documents its clock, reset and address inputs.

mod adc;
mod dma;
mod exti;
pub mod extra;
mod fdcan;
mod gpio;
mod gpiod;
mod i2c;
mod interrupts;
mod iwdg;
mod nvic;
mod octospi;
mod pwm_timer;
mod rcc;
mod rtc_backup;
pub mod soc;
mod spi;
mod systick;
mod tim2;
mod usart;
mod usart3;
mod usb;

pub use adc::Adc1;
pub use dma::{Dma1, Dma1 as Dma1Stream0, DmaBeat};
pub use exti::Exti;
pub use extra::{Adc3, Bdma, CrcUnit, Dcmi, RtcCalendar, Wwdg1};
pub use fdcan::{CanFrame, CanLevel, Fdcan1, FdcanRecovery};
pub use gpio::{GpioError, GpioOutput};
pub use gpiod::{GpioDrive, Gpiod};
pub use i2c::{I2c, I2cTarget};
pub use interrupts::Interrupts;
pub use iwdg::Iwdg;
pub use nvic::{Exception, Nvic};
pub use octospi::{OctoSpi, OctoSpiPhase, OctoSpiTransaction};
pub use pwm_timer::{PwmEvents, PwmOutput, PwmTimer, PwmTimerKind};
pub use rcc::{Rcc, ResetCause};
pub use rtc_backup::RtcBackup;
pub use soc::{
    CacheHazard, CacheMemory, CachePolicy, CacheStats, CanBus, CanId, Crs, DataCache, Dbgmcu,
    DmaController, DmaMemory, FdcanBank, FdcanCluster, FlashCtrl, GpioBanks, Mpu, MpuAccess,
    NoTarget, OctoSpim, PinLevel, Region, Rng, Scb, SerialBank, Stm32h723, SystemBlock, WireFrame,
    policy_for,
};
pub use spi::Spi;
pub use systick::SysTick;
pub use tim2::Tim2;
pub use usart::UsartTx;
pub use usart3::RxEvent;
pub use usb::UsbOtgHs;

/// Diagnostic for a register transaction outside a device's supported subset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum RegisterError {
    /// The register, alignment or transfer direction is unsupported.
    Access,
    /// Reserved bits, a disabled mode or another unmodeled configuration was requested.
    Configuration,
    /// The operation requires a different device state.
    State,
}

impl core::fmt::Display for RegisterError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Access => "unsupported register access",
            Self::Configuration => "unsupported device configuration",
            Self::State => "operation is unavailable in this device state",
        })
    }
}

impl core::error::Error for RegisterError {}
