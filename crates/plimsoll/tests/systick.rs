//! PM0253 Rev 6 §4.4, RM0468 Rev 3 §19.1.1 and Arm DDI 0403E.e §B3.3.
//! Drive the register interface with literal system addresses and little-endian words.

use plimsoll::stm32h723::{RegisterError, SysTick};

fn read(timer: &mut SysTick, address: u32) -> u32 {
    let mut data = [0; 4];
    timer.read(address, &mut data).unwrap();
    u32::from_le_bytes(data)
}

fn configure(reload: u32, control: u32) -> SysTick {
    let mut timer = SysTick::default();
    timer.write(0xe000_e014, &reload.to_le_bytes()).unwrap();
    timer.write(0xe000_e018, &[0; 4]).unwrap();
    timer.write(0xe000_e010, &control.to_le_bytes()).unwrap();
    timer
}

#[test]
fn reset_leaves_the_counter_unknown_and_uses_the_device_calibration() {
    let mut timer = SysTick::default();
    assert_eq!(read(&mut timer, 0xe000_e010), 4);
    assert_eq!(read(&mut timer, 0xe000_e01c), 0x3e8);
    assert!(!timer.advance(u64::MAX, u64::MAX));
    for address in [0xe000_e014, 0xe000_e018] {
        let mut data = [0xa5; 4];
        assert_eq!(timer.read(address, &mut data), Err(RegisterError::State));
        assert_eq!(data, [0xa5; 4]);
        assert_eq!(
            timer.write(0xe000_e010, &[7, 0, 0, 0]),
            Err(RegisterError::State)
        );
        assert_eq!(read(&mut timer, 0xe000_e010), 4);
        timer.write(address, &[0xff, 0xff, 0xff, 0]).unwrap();
    }
    assert_eq!(read(&mut timer, 0xe000_e014), 0xff_ffff);
    assert_eq!(read(&mut timer, 0xe000_e018), 0);
}

#[test]
fn a_zero_transition_requests_an_exception_even_if_countflag_is_already_set() {
    let mut timer = configure(2, 7);
    assert!(!timer.advance(1, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 2);
    assert!(!timer.advance(1, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 1);
    assert!(timer.advance(1, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 0);
    assert!(!timer.advance(0, 8));
    assert!(timer.advance(3, 0));
    assert_eq!(read(&mut timer, 0xe000_e010), 0x1_0007);
    assert_eq!(read(&mut timer, 0xe000_e010), 7);
}

#[test]
fn countflag_tracks_polling_even_when_interrupt_requests_are_disabled() {
    let mut timer = configure(1, 5);
    assert!(!timer.advance(2, 0));
    timer.write(0xe000_e010, &[7, 0, 0, 0]).unwrap();
    assert!(!timer.advance(1, 0));
    assert_eq!(read(&mut timer, 0xe000_e010), 0x1_0007);
    timer.write(0xe000_e010, &[7, 0, 1, 0]).unwrap();
    assert_eq!(read(&mut timer, 0xe000_e010), 7);
    assert!(timer.advance(1, 0));
    assert!(!timer.advance(1, 0));
    timer.write(0xe000_e018, &[0xff; 4]).unwrap();
    assert_eq!(read(&mut timer, 0xe000_e018), 0);
    assert_eq!(read(&mut timer, 0xe000_e010), 7);
    assert!(!timer.advance(1, 0));
    assert!(timer.advance(1, 0));
}

#[test]
fn a_live_reload_change_waits_for_the_next_wrap_and_zero_stops_future_wraps() {
    let mut timer = configure(4, 7);
    assert!(!timer.advance(2, 0));
    timer.write(0xe000_e014, &[0; 4]).unwrap();
    assert_eq!(read(&mut timer, 0xe000_e018), 3);
    assert!(timer.advance(3, 0));
    assert_eq!(read(&mut timer, 0xe000_e010), 0x1_0007);
    assert!(!timer.advance(u64::MAX, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 0);
    assert_eq!(read(&mut timer, 0xe000_e010), 7);
    timer.write(0xe000_e014, &[3, 0, 0, 0]).unwrap();
    assert!(!timer.advance(1, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 3);
}

#[test]
fn disabling_freezes_the_count_and_only_the_selected_clock_can_resume_it() {
    let mut timer = configure(3, 7);
    assert!(!timer.advance(1, 1234));
    timer.write(0xe000_e010, &[2, 0, 0, 0]).unwrap();
    assert!(!timer.advance(u64::MAX, u64::MAX));
    assert_eq!(read(&mut timer, 0xe000_e018), 3);
    timer.write(0xe000_e010, &[3, 0, 0, 0]).unwrap();
    assert!(!timer.advance(u64::MAX, 2));
    assert_eq!(read(&mut timer, 0xe000_e018), 1);
    assert!(timer.advance(0, 1));
    assert_eq!(read(&mut timer, 0xe000_e010), 0x1_0003);
}

#[test]
fn a_single_batch_can_span_the_full_u64_range_of_clock_edges() {
    let mut timer = configure(0xff_ffff, 7);
    assert!(timer.advance(u64::MAX, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 1);
    assert!(timer.advance(1, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 0);
    assert_eq!(read(&mut timer, 0xe000_e010), 0x1_0007);
    assert!(!timer.advance(0xff_ffff, 0));
    assert_eq!(read(&mut timer, 0xe000_e018), 1);
}

#[test]
fn rejected_transactions_preserve_registers_countflag_and_read_destinations() {
    let mut timer = configure(2, 7);
    assert!(timer.advance(3, 0));
    let before = timer;
    for (address, width) in [
        (0xe000_e010, 1),
        (0xe000_e010, 2),
        (0xe000_e011, 4),
        (0xe000_e020, 4),
        (u32::MAX, 4),
    ] {
        let mut data = [0xa5; 4];
        assert_eq!(
            timer.read(address, &mut data[..width]),
            Err(RegisterError::Access)
        );
        assert_eq!(
            timer.write(address, &data[..width]),
            Err(RegisterError::Access)
        );
        assert_eq!(data, [0xa5; 4]);
    }
    assert_eq!(
        timer.write(0xe000_e01c, &[0; 4]),
        Err(RegisterError::Access)
    );
    assert_eq!(
        timer.write(0xe000_e010, &[8, 0, 0, 0]),
        Err(RegisterError::Configuration)
    );
    assert_eq!(
        timer.write(0xe000_e014, &[0, 0, 0, 1]),
        Err(RegisterError::Configuration)
    );
    assert_eq!(timer, before);
}

#[test]
fn batched_time_agrees_with_individual_clock_edges_across_reload_changes() {
    for old in 0..=8 {
        for current in 0..=old {
            let mut start = configure(old, 7);
            assert_eq!(
                start.advance(u64::from(1 + old - current), 0),
                current == 0 && old != 0
            );
            read(&mut start, 0xe000_e010);
            for reload in 0_u32..=8 {
                start.write(0xe000_e014, &reload.to_le_bytes()).unwrap();
                let mut count = current;
                let mut requested = false;
                for clocks in 0..=32 {
                    let mut timer = start;
                    assert_eq!(timer.advance(clocks, 0), requested);
                    assert_eq!(read(&mut timer, 0xe000_e018), count);
                    assert_eq!(read(&mut timer, 0xe000_e010) >> 16, u32::from(requested));
                    requested |= count == 1;
                    count = if count == 0 { reload } else { count - 1 };
                }
            }
        }
    }
}
