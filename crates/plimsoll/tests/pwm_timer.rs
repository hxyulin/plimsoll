//! RM0468 Rev 3 §§43.4, 44.4 and 45.4. Offsets are relative to each timer.

use plimsoll::stm32h723::{PwmTimer, PwmTimerKind::*, RegisterError};

#[test]
fn widths_registers_and_output_gates_depend_on_the_timer() {
    for kind in [Tim1, Tim3, Tim5, Tim12] {
        let mut t = PwmTimer::new(kind);
        let max = if kind == Tim5 { u32::MAX } else { 65535 };
        assert_eq!(t.read32(0x2c), Ok(max));
        for offset in [0, 4, 12, 16, 24, 32, 36, 40, 52, 56] {
            assert_eq!(t.read32(offset), Ok(0));
        }
        assert_eq!(t.read32(0x44).is_ok(), kind == Tim1);
        for offset in [0x1c, 0x3c, 0x40] {
            assert_eq!(t.read32(offset).is_ok(), kind != Tim12);
        }
        if kind == Tim12 {
            let saved = t;
            assert_eq!(t.write32(0x1c, 0), Ok(()));
            assert_eq!(t.write16(0x1c, 0), Ok(()));
            assert_eq!(t.write32(0x1c, 0x60), Err(RegisterError::Configuration));
            assert_eq!(t, saved);
        }
        assert!(t.channel_output(0).is_err());
        assert_eq!(t.channel_output(3).is_ok(), kind != Tim12);
        t.write16(0x18, 0x6000).unwrap();
        t.write16(0x20, 0x10).unwrap();
        t.write32(0x38, max).unwrap();
        t.write16(0, 1).unwrap();
        assert_eq!(t.channel_output(2).unwrap().enabled, kind != Tim1);
        if kind == Tim1 {
            t.write16(0x44, 0x8000).unwrap();
            assert!(t.channel_output(2).unwrap().enabled);
        }
        let saved = t;
        for (offset, value) in [
            (0, 8),
            (8, 0),
            (0x14, 3),
            (0x18, 0x4060),
            (0x20, 4),
            (0x28, 65536),
            (0x35, 0),
            (0x10, 32),
        ] {
            assert!(t.write32(offset, value).is_err());
            assert_eq!(t, saved);
        }
        if kind != Tim5 {
            for offset in [0x24, 0x2c, 0x34, 0x38] {
                assert_eq!(t.write32(offset, 65536), Err(RegisterError::Configuration));
            }
        }
        if kind != Tim1 {
            assert_eq!(t.write32(0x44, 0x8000), Err(RegisterError::Access));
        }
        if kind == Tim12 {
            for (offset, value) in [(4, 8), (12, 8), (12, 256), (0x20, 256), (0x3c, 0)] {
                assert!(t.write32(offset, value).is_err());
            }
        }
        assert_eq!(t, saved);
    }
}

#[test]
fn tim5_halfword_reads_select_lanes_and_writes_zero_other_lane() {
    let mut t = PwmTimer::new(Tim5);
    t.write32(0x40, 0xaabb_ccdd).unwrap();
    assert_eq!(t.read16(0x40), Ok(0xccdd));
    assert_eq!(t.read16(0x42), Ok(0xaabb));
    t.write16(0x42, 0x1234).unwrap();
    assert_eq!(t.read32(0x40), Ok(0x1234_0000));
    assert_eq!(t.read16(0x42), Ok(0x1234));
    t.write16(0x40, 0x5678).unwrap();
    assert_eq!(t.read32(0x40), Ok(0x0000_5678));
    t.write16(0x28, 65535).unwrap();
    t.write16(0x14, 1).unwrap();
    t.write32(0, 1).unwrap();
    assert_eq!(t.channel_output(4).unwrap().period_clocks, 1 << 48);
    t.write32(0x24, u32::MAX).unwrap();
    assert_eq!(t.advance_clocks(65535).updates, 1);
    assert_eq!(t.advance_clocks(1).updates, 1);
    assert_eq!(t.read32(0x24), Ok(0));
}

#[test]
fn pwm_mode_and_polarity_apply_to_the_active_compare() {
    for (mode, polarity, invert) in [
        (0x68, 1, false),
        (0x78, 1, true),
        (0x68, 3, true),
        (0x78, 3, false),
    ] {
        let mut t = PwmTimer::new(Tim3);
        for (offset, value) in [
            (0x1c, mode),
            (0x20, polarity << 8),
            (0x2c, 3),
            (0x28, 1),
            (0x3c, 1),
            (0x14, 1),
            (0, 0x81),
            (0x3c, 5),
            (0x2c, 4),
        ] {
            t.write32(offset, value).unwrap();
        }
        for clock in 0..8 {
            let p = t.channel_output(3).unwrap();
            assert!(p.enabled);
            assert_eq!(p.period_clocks, 8);
            assert_eq!(p.high_clocks, if invert { 6 } else { 2 });
            assert_eq!(p.active_level, (clock < 2) ^ invert);
            t.advance_clocks(1);
        }
        assert_eq!(
            t.channel_output(3).unwrap().high_clocks,
            if invert { 0 } else { 10 }
        );
    }
}

#[test]
fn batches_match_a_single_clock_reference_across_overflow_and_compare_boundaries() {
    for arr in 1..=8 {
        for target in 0..=arr + 1 {
            for div in 1..=4 {
                let mut t = PwmTimer::new(Tim3);
                for (offset, value) in [
                    (0x2c, arr),
                    (0x34, target),
                    (0x28, div - 1),
                    (0, 4),
                    (0x14, 1),
                    (12, 0x303),
                    (0, 1),
                ] {
                    t.write32(offset, value).unwrap();
                }
                t.advance_clocks(0);
                let mut cnt = 0;
                let mut phase = 0;
                for clocks in [0, 1, 2, 7, 31, 128, 1] {
                    let (mut wraps, mut matches) = (0, 0);
                    for _ in 0..clocks {
                        phase += 1;
                        if phase == div {
                            phase = 0;
                            cnt = (cnt + 1) % (arr + 1);
                            wraps += u64::from(cnt == 0);
                            matches += u64::from(cnt == target || (cnt == 0 && target > arr));
                        }
                    }
                    let e = t.advance_clocks(clocks);
                    assert_eq!(
                        (e.updates, e.update_dma, e.channel_dma),
                        (wraps, wraps, [matches, 0, 0, 0])
                    );
                    assert_eq!(t.read32(0x24), Ok(cnt));
                    assert_eq!(t.interrupt_pending(), wraps + matches > 0);
                    t.write32(16, 0).unwrap();
                    assert!(!t.interrupt_pending());
                }
            }
        }
    }
}

#[test]
fn software_updates_and_ccds_obey_urs_and_udis() {
    let mut t = PwmTimer::new(Tim3);
    t.write32(12, 0x500).unwrap();
    t.write32(4, 8).unwrap();
    t.write32(0x2c, 1).unwrap();
    for (control, updates, dma) in [(2, 0, 0), (4, 1, 0), (0, 1, 1)] {
        t.write32(0, control).unwrap();
        t.write32(0x14, 1).unwrap();
        let e = t.advance_clocks(0);
        assert_eq!(
            (e.updates, e.update_dma, e.channel_dma),
            (updates, dma, [0, dma, 0, 0])
        );
        assert_eq!(t.read32(16), Ok(dma as u32));
    }
    t.write32(0, 1).unwrap();
    assert_eq!(t.advance_clocks(u32::MAX).channel_dma[1], 2_147_483_647);
}

#[test]
fn the_zero_match_after_an_arr_match_is_lost_even_across_batches() {
    // ES0491 Rev 9 §2.14.2.
    let mut t = PwmTimer::new(Tim3);
    for (offset, value) in [
        (0x2c, 3),
        (0x34, 3),
        (0x18, 0x68),
        (0x34, 0),
        (12, 0x200),
        (0, 1),
    ] {
        t.write32(offset, value).unwrap();
    }
    assert_eq!(t.advance_clocks(3).channel_dma[0], 1);
    t.write32(16, 0).unwrap();
    assert_eq!(t.advance_clocks(1).channel_dma[0], 0);
    assert_eq!(t.read32(16).unwrap() & 2, 0);
    assert_eq!(t.advance_clocks(4).channel_dma[0], 1);
}

#[test]
fn one_batch_crosses_a_prescaler_reload_then_stops_on_a_zero_period() {
    let mut t = PwmTimer::new(Tim1);
    for (offset, value) in [
        (0x2c, 3),
        (0x28, 1),
        (0x14, 1),
        (0, 0x81),
        (0x28, 2),
        (0x2c, 1),
        (0x0c, 0x100),
    ] {
        t.write32(offset, value).unwrap();
    }
    t.advance_clocks(0);
    assert_eq!(t.advance_clocks(7).updates, 0);
    let before = t;
    assert_eq!(t.write32(0, 1), Err(RegisterError::State));
    assert_eq!(t.write32(0x24, 4), Err(RegisterError::State));
    assert_eq!(t, before);
    let events = t.advance_clocks(17);
    assert_eq!((events.updates, events.update_dma), (3, 3));
    assert_eq!(t.read32(0x24), Ok(1));
    t.write32(0x2c, 0).unwrap();
    assert_eq!(t.advance_clocks(2).updates, 1);
    assert_eq!(t.advance_clocks(u32::MAX).updates, 0);
    assert_eq!(t.read32(0x24), Ok(0));
}

#[test]
fn update_suppression_leaves_compare_flags_and_dma_running() {
    let mut t = PwmTimer::new(Tim3);
    for (offset, value) in [(0x2c, 1), (0x40, 1), (0x0c, 0x1111), (0, 3)] {
        t.write32(offset, value).unwrap();
    }
    let events = t.advance_clocks(9);
    assert_eq!((events.updates, events.update_dma), (0, 0));
    assert_eq!(events.channel_dma, [0, 0, 0, 5]);
    assert_eq!(t.read32(0x10), Ok(0x1e));
    t.write16(0x10, 0x0f).unwrap();
    assert_eq!(t.read32(0x10), Ok(0x0e));
    assert!(!t.interrupt_pending());
}
