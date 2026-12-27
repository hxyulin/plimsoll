//! PM0253 Rev 6 §§2.4.5–6, 4.2.9 and Table 56, RM0468 Rev 3 §19.1.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Exception, Nvic};

#[kani::proof]
#[kani::unwind(7)]
fn only_a_higher_group_can_interrupt_dma_and_a_held_level_repends_on_return() {
    let mut nvic = Nvic::default();
    let group: u8 = kani::any();
    kani::assume(group < 8);
    let dma: u8 = kani::any();
    let tick: u8 = kani::any();
    let masked: bool = kani::any();
    let asserted: bool = kani::any();

    nvic.write(0xe000_ed0c, &[0, group, 0xfa, 5]).unwrap();
    nvic.write(0xe000_e100, &[0, 8, 0, 0]).unwrap();
    nvic.write(0xe000_e40b, &[dma]).unwrap();
    nvic.write(0xe000_ed23, &[tick]).unwrap();
    let irq = Exception::External(11);
    nvic.set_level(11, true).unwrap();
    nvic.accept(irq, false).unwrap();
    nvic.pend(Exception::SysTick).unwrap();

    let group_mask = [0xf0, 0xf0, 0xf0, 0xf0, 0xe0, 0xc0, 0x80, 0][usize::from(group)];
    let preempts = !masked && (tick & group_mask) < (dma & group_mask);
    assert_eq!(nvic.select(masked), preempts.then_some(Exception::SysTick));

    nvic.write(0xe000_ed04, &(1u32 << 25).to_le_bytes())
        .unwrap();
    nvic.set_level(11, asserted).unwrap();
    nvic.complete(irq).unwrap();
    assert_eq!(nvic.select(false), asserted.then_some(irq));
}
