//! RM0468 Rev 3 §§49.4–6. WWDG1 with EWI enabled, phase zero and normal supply.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::Wwdg1;

fn running() -> (Wwdg1, u8, u8, u64) {
    let t_init: u8 = kani::any();
    let window: u8 = kani::any();
    let wdgtb: u8 = kani::any();
    kani::assume((0x40..=0x7f).contains(&t_init));
    kani::assume((0x40..=0x7f).contains(&window));
    kani::assume(wdgtb <= 7);

    let mut w = Wwdg1::default();
    w.write32(4, (u32::from(wdgtb) << 11) | 0x200 | u32::from(window))
        .unwrap();
    w.write32(0, 0x80 | u32::from(t_init)).unwrap();
    (w, t_init, window, 4096_u64 << wdgtb)
}

#[kani::proof]
fn exact_timeout_and_early_refresh_reset_boundaries() {
    let (mut w, t_init, _, period) = running();
    let steps = t_init - 0x40;
    let cycles = u64::from(steps) * period;
    if cycles != 0 {
        let mut before = w;
        assert!(!before.advance_pclk_cycles(cycles - 1));
        assert!(!before.interrupt_pending());
    }
    assert!(!w.advance_pclk_cycles(cycles));
    assert_eq!(w.read32(0), Ok(0xc0));
    // Loading 0x40 directly does not generate a decrement in this model.
    assert_eq!(w.read32(8), Ok(u32::from(steps != 0)));
    assert_eq!(w.interrupt_pending(), steps != 0);
    assert!(!w.advance_pclk_cycles(period - 1));
    assert!(w.advance_pclk_cycles(1));
    assert_eq!(w, Wwdg1::default());
}

// RM0468 §49.4 compares the counter before reload with the programmed window.
#[kani::proof]
fn a_refresh_resets_exactly_above_the_window() {
    let (mut w, t_init, window, period) = running();
    let c: u8 = kani::any();
    kani::assume((0x40..=t_init).contains(&c));
    assert!(!w.advance_pclk_cycles(u64::from(t_init - c) * period));
    assert_eq!(w.read32(0), Ok(0x80 | u32::from(c)));
    w.write32(0, 0x7f).unwrap();
    assert_eq!(w.advance_pclk_cycles(0), c > window);
    assert!(!w.advance_pclk_cycles(0));
}
