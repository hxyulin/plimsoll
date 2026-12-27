//! RM0468 Rev 3 §§50.2, 50.3.3, 50.3.6 and 50.4.

use plimsoll::stm32h723::{Iwdg, RegisterError};

#[test]
fn locked_writes_are_inert_and_every_non_unlock_key_restores_protection() {
    for key in [0, 0xaaaa, 0xcccc, 0xffff] {
        let mut w = Iwdg::default();
        w.write16(0, 0x5555).unwrap();
        w.write16(0, key).unwrap();
        let before = w;
        for (offset, reset) in [(4, 0), (8, 4095), (16, 4095)] {
            w.write32(offset, 1).unwrap();
            assert_eq!(w.read32(offset), Ok(reset));
        }
        assert_eq!(w.read16(0), Ok(0));
        assert_eq!(w.read32(12), Ok(0));
        for (offset, value) in [(0, 65536), (4, 8), (8, 4096), (16, 4096), (12, 0), (1, 0)] {
            assert!(w.write32(offset, value).is_err());
        }
        assert_eq!(w, before);
    }
}

#[test]
fn each_setting_has_its_own_update_flag() {
    let mut w = Iwdg::default();
    w.write32(0, 0x5555).unwrap();
    for (offset, flags) in [(4, 1), (8, 3), (16, 7)] {
        w.write32(offset, 2).unwrap();
        assert_eq!(w.read32(12), Ok(flags));
        let before = w;
        assert_eq!(w.write32(offset, 3), Err(RegisterError::State));
        assert_eq!(w, before);
        w.advance_lsi_cycles(2);
    }
    for flags in [6, 4, 4, 0] {
        assert_eq!(w.read32(12), Ok(flags));
        w.advance_lsi_cycles(1);
    }
}

#[test]
fn the_first_interval_uses_the_reset_counter_and_zero_counts_once() {
    for (pr, divider) in [4, 8, 16, 32, 64, 128, 256, 256].into_iter().enumerate() {
        let mut w = Iwdg::default();
        w.write32(0, 0x5555).unwrap();
        w.write32(4, pr as u32).unwrap();
        w.write32(8, 0).unwrap();
        w.write32(0, 0xcccc).unwrap();
        assert!(!w.advance_lsi_cycles(4096 * divider - 1));
        w.write32(0, 0xaaaa).unwrap();
        assert!(!w.advance_lsi_cycles(divider - 1));
        assert!(w.advance_lsi_cycles(1));
        assert_eq!(w, Iwdg::default());
        assert!(!w.advance_lsi_cycles(u64::MAX));
    }
}

#[test]
fn a_changed_window_reloads_and_equality_is_in_range() {
    for (elapsed, early) in [(19, true), (20, false), (39, false)] {
        let mut w = Iwdg::default();
        for (offset, value) in [(0, 0xcccc), (0, 0x5555), (8, 9), (16, 4)] {
            w.write32(offset, value).unwrap();
        }
        assert!(!w.advance_lsi_cycles(elapsed));
        w.write32(0, 0xaaaa).unwrap();
        assert_eq!(w.advance_lsi_cycles(0), early);
        if !early {
            assert!(!w.advance_lsi_cycles(39));
            assert!(w.advance_lsi_cycles(1));
        }
    }
}

#[test]
fn changing_the_divider_preserves_the_counter_and_restarts_its_partial_tick() {
    let mut w = Iwdg::default();
    w.write32(0, 0xcccc).unwrap();
    assert!(!w.advance_lsi_cycles(4094 * 4 + 3));
    w.write32(0, 0x5555).unwrap();
    w.write32(4, 2).unwrap();
    w.write32(8, 100).unwrap();
    assert!(!w.advance_lsi_cycles(31));
    assert!(w.advance_lsi_cycles(1));
}
