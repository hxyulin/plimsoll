//! RM0468 Rev 3 §§44.3.1–2 and 44.4.1, 4–6, 12–17. All offsets are port-relative.

use plimsoll::stm32h723::{RegisterError, Tim2};

#[test]
fn a_software_update_resets_the_divider_but_urs_suppresses_only_its_request() {
    let mut timer = Tim2::default();
    assert_eq!(timer.read32(0x2c).unwrap(), u32::MAX);
    timer.write32(0x14, 1).unwrap();
    assert_eq!(timer.read32(0x10).unwrap() & 1, 1);
    timer.write32(0x10, 0).unwrap();
    timer.write32(0x00, 5).unwrap(); // URS, CEN
    timer.write32(0x28, 3).unwrap();
    timer.write32(0x14, 1).unwrap();
    timer.advance_clocks(7);
    assert_eq!(timer.read32(0x24).unwrap(), 1);
    timer.write32(0x14, 1).unwrap();
    timer.advance_clocks(3);
    assert_eq!(timer.read32(0x24).unwrap(), 0);
    assert_eq!(timer.read32(0x10).unwrap() & 1, 0);
    timer.write32(0x24, u32::MAX).unwrap();
    timer.advance_clocks(1);
    assert_eq!(timer.read32(0x24).unwrap(), 0);
    assert_eq!(timer.read32(0x10).unwrap() & 1, 1);
}

#[test]
fn the_first_wrap_transfers_both_preloads_before_consuming_the_remaining_clocks() {
    let mut timer = Tim2::default();
    timer.write32(0x2c, 3).unwrap();
    timer.write32(0x28, 2).unwrap();
    timer.write32(0x00, 0x85).unwrap(); // ARPE, URS, CEN
    timer.write32(0x14, 1).unwrap();
    timer.write32(0x28, 1).unwrap();
    timer.write32(0x2c, 4).unwrap();
    assert_eq!(timer.read32(0x2c).unwrap(), 4); // Visible preload, old period still active.
    timer.advance_clocks(11);
    assert_eq!(timer.read32(0x24).unwrap(), 3);
    assert_eq!(timer.read32(0x10).unwrap() & 1, 0);
    // One remaining clock to wrap, two complete ten-clock periods and eight clocks.
    timer.advance_clocks(29);
    assert_eq!(timer.read32(0x24).unwrap(), 4);
    assert_eq!(timer.read32(0x10).unwrap() & 1, 1);
    timer.write32(0x10, 0).unwrap();
    timer.advance_clocks(2);
    assert_eq!(timer.read32(0x24).unwrap(), 0);
    assert_eq!(timer.read32(0x10).unwrap() & 1, 1);
}

#[test]
fn suppressing_updates_keeps_the_old_prescaler_through_both_ug_and_overflow() {
    let mut timer = Tim2::default();
    timer.write32(0x2c, 2).unwrap();
    timer.write32(0x28, 3).unwrap();
    timer.write32(0x00, 3).unwrap(); // UDIS, CEN
    timer.write32(0x14, 1).unwrap();
    timer.advance_clocks(4);
    assert_eq!(timer.read32(0x24).unwrap(), 1);
    assert_eq!(timer.read32(0x10).unwrap() & 1, 0);
    timer.write32(0x00, 1).unwrap();
    timer.advance_clocks(5); // wrap in two, then three clocks into the new divider
    assert_eq!(timer.read32(0x24).unwrap(), 0);
    timer.advance_clocks(1);
    assert_eq!(timer.read32(0x24).unwrap(), 1);
}

#[test]
fn batched_clocks_match_individual_input_edges_for_small_periods_and_compare_values() {
    for top in 0..=10 {
        for target in 0..=top + 1 {
            for divide in 1..=5 {
                let mut timer = Tim2::default();
                timer.write32(0x2c, top).unwrap();
                timer.write32(0x28, divide - 1).unwrap();
                timer.write32(0x34, target).unwrap();
                timer.write32(0x00, 5).unwrap();
                timer.write32(0x14, 1).unwrap();
                let (mut count, mut phase) = (0, 0);
                for clocks in [0, 1, 3, 2, 11, 5, 27, 149] {
                    let mut flags = 0;
                    for _ in 0..clocks {
                        if top != 0 {
                            phase += 1;
                            if phase == divide {
                                phase = 0;
                                count = (count + 1) % (top + 1);
                                if count == 0 {
                                    flags |= 1;
                                }
                                if count == target || (count == 0 && target > top) {
                                    flags |= 2;
                                }
                            }
                        }
                    }
                    timer.advance_clocks(clocks);
                    assert_eq!(timer.read32(0x24).unwrap(), count);
                    assert_eq!(timer.read32(0x10).unwrap() & 3, flags);
                    assert!(!timer.interrupt_pending());
                    timer.write32(0x0c, 2).unwrap();
                    assert_eq!(timer.interrupt_pending(), flags & 2 != 0);
                    timer.write32(0x10, !1).unwrap();
                    assert_eq!(timer.read32(0x10).unwrap() & 3, flags & 2);
                    timer.write32(0x10, 0).unwrap();
                    timer.write32(0x0c, 0).unwrap();
                }
            }
        }
    }
}

#[test]
fn an_unsupported_configuration_does_not_change_the_running_counter() {
    let mut timer = Tim2::default();
    timer.write32(0x00, 1).unwrap();
    timer.advance_clocks(2);
    let before = timer;
    for (offset, value) in [(0, 0x11), (0x35, 0), (0x28, 65536), (0x2c, 1)] {
        assert!(timer.write32(offset, value).is_err());
        assert_eq!(timer, before);
    }
}

#[test]
fn four_compare_channels_latch_independent_events_across_the_full_counter_range() {
    let mut timer = Tim2::default();
    for (offset, target) in [(0x34, 1), (0x38, 2), (0x3c, u32::MAX), (0x40, 0)] {
        timer.write32(offset, target).unwrap();
    }
    timer.advance_clocks(u32::MAX);
    assert_eq!(timer.read32(0x24).unwrap(), 0);
    timer.write32(0x00, 1).unwrap();
    timer.advance_clocks(u32::MAX);
    assert_eq!(timer.read32(0x24).unwrap(), u32::MAX);
    assert_eq!(timer.read32(0x10).unwrap(), 0x0e);
    timer.write32(0x10, 0).unwrap();
    timer.advance_clocks(1);
    assert_eq!(timer.read32(0x10).unwrap(), 0x11);
    timer.write32(0x14, 0x0a).unwrap(); // CC1G and CC3G
    assert_eq!(timer.read32(0x10).unwrap(), 0x1b);
}

#[test]
fn a_prescaler_halfword_latches_at_update_and_other_halfwords_fail() {
    let mut timer = Tim2::default();
    for offset in [0x24, 0x27, 0x29, 0x2a] {
        assert_eq!(timer.read16(offset), Err(RegisterError::Access));
        assert_eq!(timer.write16(offset, 5), Err(RegisterError::Access));
    }
    timer.write16(0x28, 4).unwrap();
    assert_eq!(timer.read32(0x28), Ok(4));
    assert_eq!(timer.read16(0x28), Ok(4));
    timer.write32(0, 1).unwrap();
    timer.advance_clocks(4);
    assert_eq!(timer.read32(0x24), Ok(4));
    timer.write32(0x14, 1).unwrap();
    timer.advance_clocks(4);
    assert_eq!(timer.read32(0x24), Ok(0));
    timer.advance_clocks(1);
    assert_eq!(timer.read32(0x24), Ok(1));
}

#[test]
fn live_compare_writes_match_only_on_future_counter_edges() {
    let mut timer = Tim2::default();
    timer.write32(0, 1).unwrap();
    timer.advance_clocks(10);
    for (channel, target) in [11, 13, 10, 9].into_iter().enumerate() {
        timer.write32(0x34 + 4 * channel as u32, target).unwrap();
    }
    assert_eq!(timer.read32(0x10), Ok(0));
    timer.advance_clocks(2);
    assert_eq!(timer.read32(0x10), Ok(2));
    timer.advance_clocks(1);
    assert_eq!(timer.read32(0x10), Ok(6));
}

#[test]
fn only_a_channel_that_matched_arr_misses_its_next_match_at_zero() {
    let mut timer = Tim2::default();
    timer.write32(0x2c, 4).unwrap();
    timer.write32(0x34, 4).unwrap();
    timer.write32(0x38, 3).unwrap();
    timer.write32(0, 1).unwrap();
    timer.advance_clocks(4);
    assert_eq!(timer.read32(0x10), Ok(6));

    timer.write32(0x10, 0).unwrap();
    timer.write32(0x34, 0).unwrap();
    timer.write32(0x38, 0).unwrap();
    timer.advance_clocks(0);
    timer.advance_clocks(1);
    assert_eq!(timer.read32(0x10), Ok(0x1d));

    timer.write32(0x10, 0).unwrap();
    timer.advance_clocks(5);
    assert_eq!(timer.read32(0x10), Ok(0x1f));
}
