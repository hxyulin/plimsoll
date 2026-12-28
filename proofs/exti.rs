//! RM0468 Rev 3 §§12.4.2–5, 20.5, 20.6.18, 20.6.20 and Tables 140, 144.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{Exti, RegisterError};

#[kani::proof]
#[kani::unwind(9)]
fn masked_edges_never_latch_pending_bits_and_unmasked_edges_route_to_exact_irq() {
    let port = kani::any::<u8>() & 7;
    let pin = kani::any::<u8>() & 15;
    let rising: bool = kani::any();
    let masked: bool = kani::any();
    let bit = 1 << pin;
    let mut exti = Exti::default();
    let route = u32::from(port) << (4 * (pin % 4));
    exti.write32(0x408 + 4 * u32::from(pin / 4), route).unwrap();
    exti.write32(if rising { 0 } else { 4 }, bit).unwrap();
    exti.write32(0x80, if masked { 0 } else { bit }).unwrap();
    exti.set_pin_level(port, pin, !rising).unwrap();
    assert_eq!(exti.read32(0x88).unwrap(), 0);
    exti.set_pin_level(port, pin, rising).unwrap();
    assert_eq!(exti.read32(0x88).unwrap(), if masked { 0 } else { bit });

    let irq = match pin {
        0..=4 => 6 + pin,
        5..=9 => 23,
        _ => 40,
    };
    assert!(exti.pending_irqs().eq((!masked).then_some(irq)));
    exti.write32(0x88, bit).unwrap();
    assert_eq!(exti.read32(0x88).unwrap(), 0);
    assert_eq!(exti.pending_irqs().next(), None);
}

#[kani::proof]
#[kani::unwind(23)]
fn invalid_port_pin_or_offset_never_mutates_exti_state() {
    let port: u8 = kani::any();
    let pin: u8 = kani::any();
    kani::assume(!matches!(
        (port, pin),
        (0..=7, 0..=15) | (9, 8..=11) | (10, 0..=2)
    ));
    let offset: u32 = kani::any();
    kani::assume(!matches!(
        offset,
        0 | 4 | 8 | 0x80 | 0x88 | 0x408 | 0x40c | 0x410 | 0x414 | 0x420 | 0x748
    ));

    let mut exti = Exti::default();
    exti.write32(0x408, 0x1234).unwrap();
    exti.write32(0, 0xffff).unwrap();
    exti.write32(4, 0x5555).unwrap();
    exti.write32(0x80, 0xffff).unwrap();
    exti.set_pin_level(4, 0, true).unwrap();
    let before = exti;
    assert_eq!(
        exti.set_pin_level(port, pin, kani::any()),
        Err(RegisterError::Configuration)
    );
    assert_eq!(exti, before);
    assert_eq!(exti.read32(offset), Err(RegisterError::Access));
    assert_eq!(
        exti.write32(offset, kani::any()),
        Err(RegisterError::Access)
    );
    assert_eq!(exti, before);
}
