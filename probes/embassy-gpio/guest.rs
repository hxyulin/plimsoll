//! Cortex-M7 driver probe. Keel supplies an already clocked GPIOD port and stack.
#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;
use embassy_stm32::gpio::Flex;
use embassy_stm32::peripherals::{PD0, PD3, PD12, PD15};

// SAFETY: The linker script names this unique symbol as the image's only entry point.
#[unsafe(no_mangle)]
pub extern "C" fn probe() -> ! {
    // SAFETY: One fresh guest with no interrupts, other pin owners or HAL initialization.
    let (mut pd0, mut pd3, mut pd12, mut pd15) = unsafe {
        (
            Flex::new(PD0::steal()),
            Flex::new(PD3::steal()),
            Flex::new(PD12::steal()),
            Flex::new(PD15::steal()),
        )
    };

    pd0.set_high();
    pd15.set_low();
    pd3.toggle();
    pd12.toggle();
    pd0.toggle();
    pd15.toggle();

    // SAFETY: Keel stops at the marker. Trap if a debugger continues the guest.
    unsafe { asm!("bkpt #42", "udf #0", options(noreturn, nostack)) }
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: UDF always traps. It cannot be mistaken for successful completion.
    unsafe { asm!("udf #1", options(noreturn, nostack)) }
}
