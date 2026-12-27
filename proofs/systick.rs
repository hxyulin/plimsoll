//! PM0253 Rev 6 §4.4 and Arm DDI 0403E.e §B3.3. One clock sample at a time.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::SysTick;

fn read(timer: &mut SysTick, address: u32) -> u32 {
    let mut word = [0; 4];
    timer.read(address, &mut word).unwrap();
    u32::from_le_bytes(word)
}

#[kani::proof]
fn a_selected_edge_counts_down_or_reloads_and_only_one_to_zero_can_request_an_irq() {
    let count = kani::any::<u32>() & 0xff_ffff;
    let reload = kani::any::<u32>() & 0xff_ffff;
    let control = kani::any::<u32>() & 7;
    let flagged: bool = kani::any();
    let processor: bool = kani::any();
    let reference: bool = kani::any();

    // Reach all initialized states through software accesses, even count > reload.
    let mut timer = SysTick::default();
    timer.write(0xe000_e014, &1_u32.to_le_bytes()).unwrap();
    timer.write(0xe000_e018, &[0; 4]).unwrap();
    timer.write(0xe000_e010, &5_u32.to_le_bytes()).unwrap();
    if flagged {
        assert!(!timer.advance(2, 0));
    }
    timer.write(0xe000_e014, &count.to_le_bytes()).unwrap();
    assert!(!timer.advance(1, 0));
    timer.write(0xe000_e014, &reload.to_le_bytes()).unwrap();
    timer.write(0xe000_e010, &control.to_le_bytes()).unwrap();

    let request = timer.advance(u64::from(processor), u64::from(reference));
    let edge = control & 1 != 0
        && if control & 4 != 0 {
            processor
        } else {
            reference
        };
    let next = match (edge, count) {
        (false, _) => count,
        (true, 0) => reload,
        (true, n) => n - 1,
    };
    let zero = edge && count == 1;
    assert_eq!(request, zero && control & 2 != 0);
    assert_eq!(read(&mut timer, 0xe000_e018), next);
    assert_eq!(read(&mut timer, 0xe000_e014), reload);
    assert_eq!(
        read(&mut timer, 0xe000_e010),
        control | (u32::from(flagged || zero) << 16)
    );
    assert_eq!(read(&mut timer, 0xe000_e010), control);
}

#[kani::proof]
fn a_complete_period_reports_a_wrap_only_for_a_nonzero_reload_and_val_clears_it() {
    let reload = kani::any::<u32>() & 0xff_ffff;
    let clear: u32 = kani::any();
    let mut timer = SysTick::default();
    timer.write(0xe000_e014, &reload.to_le_bytes()).unwrap();
    timer.write(0xe000_e018, &[0; 4]).unwrap();
    timer.write(0xe000_e010, &7_u32.to_le_bytes()).unwrap();

    let period = u64::from(reload) + 1;
    assert_eq!(timer.advance(period, 0), reload != 0);
    assert_eq!(read(&mut timer, 0xe000_e018), 0);
    assert_eq!(read(&mut timer, 0xe000_e010) >> 16, u32::from(reload != 0));
    assert_eq!(timer.advance(period, 0), reload != 0);
    timer.write(0xe000_e018, &clear.to_le_bytes()).unwrap();
    assert_eq!(read(&mut timer, 0xe000_e010), 7);
    assert_eq!(read(&mut timer, 0xe000_e018), 0);
}
