//! RM0468 Rev 3 §§49.4–6 and Table 140. Normal supply (ES0491 Rev 9 §2.16.1).

use plimsoll::stm32h723::{RegisterError, extra::Wwdg1};

#[test]
fn every_divider_exposes_one_tick_between_early_warning_and_reset() {
    assert_eq!(Wwdg1::IRQ, 0);
    for prescaler in 0..8 {
        let mut w = Wwdg1::default();
        assert_eq!(w.read32(0), Ok(127));
        assert_eq!(w.read32(4), Ok(127));
        assert_eq!(w.read32(8), Ok(0));
        w.write32(4, 0x27f | prescaler << 11).unwrap();
        w.write32(0, 0xc1).unwrap();
        let ticks = 4096_u64 << prescaler;
        assert!(!w.advance_pclk_cycles(ticks - 1));
        assert_eq!(w.read32(0), Ok(0xc1));
        assert!(!w.advance_pclk_cycles(1));
        assert_eq!(w.read32(0), Ok(0xc0));
        assert!(w.interrupt_pending());
        w.write32(8, 1).unwrap();
        assert!(w.interrupt_pending());
        w.write32(8, 0).unwrap();
        assert!(!w.interrupt_pending());
        assert!(!w.advance_pclk_cycles(ticks - 1));
        assert!(w.advance_pclk_cycles(1));
        assert_eq!(w, Wwdg1::default());
    }
}

#[test]
fn a_refresh_at_the_window_is_valid_and_one_tick_earlier_resets() {
    let mut w = Wwdg1::default();
    w.write16(4, 0x250).unwrap();
    w.write16(0, 0xd1).unwrap();
    let mut early = w;
    early.write32(0, 0xff).unwrap();
    assert!(early.advance_pclk_cycles(0));
    assert!(!early.advance_pclk_cycles(0));
    assert!(!w.advance_pclk_cycles(4096));
    w.write32(0, 0x7f).unwrap();
    assert_eq!(w.read16(0), Ok(0xff));
    w.write32(4, 0x7f).unwrap();
    assert_eq!(w.read32(4), Ok(0x27f));
    assert!(!w.advance_pclk_cycles(0));
    w.write32(0, 0x3f).unwrap();
    assert!(w.advance_pclk_cycles(0));
}

#[test]
fn disabled_counting_sets_the_flag_without_reset_and_invalid_writes_are_atomic() {
    let mut w = Wwdg1::default();
    assert!(!w.advance_pclk_cycles(63 * 4096));
    assert_eq!(w.read32(8), Ok(1));
    assert!(!w.interrupt_pending());
    assert!(!w.advance_pclk_cycles(u64::MAX));
    let before = w;
    assert_eq!(w.write32(4, 0x400), Err(RegisterError::Configuration));
    assert_eq!(w.write32(0, 0x180), Err(RegisterError::Configuration));
    assert_eq!(w.write32(8, 2), Err(RegisterError::Configuration));
    assert_eq!(w.write32(2, 0), Err(RegisterError::Access));
    assert_eq!(w, before);
}
