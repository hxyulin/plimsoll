//! RM0468 Rev 3 §§43.3.11, 43.4, 44.3.9, 44.4, 45.3.9 and 45.4. Unprescaled PWM and compare.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{PwmTimer, PwmTimerKind};

#[kani::proof]
#[kani::unwind(3)]
fn tim1_bdtr_moe_gates_active_output_and_preload_updates_on_ug() {
    let arr: u16 = kani::any();
    let ccr: u16 = kani::any();
    let moe: bool = kani::any();
    let polarity: bool = kani::any();
    let mut timer = PwmTimer::new(PwmTimerKind::Tim1);
    timer.write32(0, 0x81).unwrap(); // ARPE, CEN
    timer.write32(0x18, 0x68).unwrap(); // PWM mode 1, OC1PE
    timer.write32(0x20, 1 | u32::from(polarity) << 1).unwrap();
    timer.write32(0x44, u32::from(moe) << 15).unwrap();
    timer.write32(0x24, 1).unwrap();

    let old = timer.channel_output(1).unwrap();
    assert_eq!(old.enabled, moe);
    timer.write16(0x2c, arr).unwrap();
    assert_eq!(timer.channel_output(1).unwrap(), old);
    timer.write16(0x34, ccr).unwrap();
    assert_eq!(timer.channel_output(1).unwrap(), old);
    assert_eq!(timer.read16(0x2c).unwrap(), arr);
    assert_eq!(timer.read16(0x34).unwrap(), ccr);

    timer.write32(0x14, 1).unwrap(); // UG
    assert_eq!(timer.read32(0x24).unwrap(), 0);
    let output = timer.channel_output(1).unwrap();
    let period = u64::from(arr) + 1;
    let high = u64::from(ccr).min(period);
    assert_eq!(output.period_clocks, period);
    assert_eq!(
        output.high_clocks,
        if polarity { period - high } else { high }
    );
    assert_eq!(output.enabled, moe && arr != 0);

    let cnt: u16 = kani::any();
    kani::assume(cnt <= arr);
    timer.write16(0x24, cnt).unwrap();
    let output = timer.channel_output(1).unwrap();
    assert_eq!(output.enabled, moe && arr != 0);
    if output.enabled {
        assert_eq!(output.active_level, (cnt < ccr) ^ polarity);
    }
}

#[kani::proof]
#[kani::unwind(5)]
fn one_clock_edge_updates_counter_overflow_and_compare_across_kinds() {
    let kind = match kani::any::<u8>() & 3 {
        0 => PwmTimerKind::Tim1,
        1 => PwmTimerKind::Tim3,
        2 => PwmTimerKind::Tim5,
        _ => PwmTimerKind::Tim12,
    };
    let arr: u32 = kani::any();
    let cnt: u32 = kani::any();
    let ccr: u32 = kani::any();
    kani::assume(kind == PwmTimerKind::Tim5 || (arr <= 0xffff && ccr <= 0xffff));
    kani::assume(cnt <= arr);

    let mut timer = PwmTimer::new(kind);
    timer.write32(0x2c, arr).unwrap();
    timer.write32(0x34, ccr).unwrap();
    timer.write32(0x24, cnt).unwrap();
    timer.write32(0, 1).unwrap();
    timer.advance_clocks(1);

    let overflow = arr != 0 && cnt == arr;
    let next = if cnt == arr { 0 } else { cnt + 1 };
    let matched = arr != 0 && (ccr == next || (overflow && ccr > arr));
    let flags = timer.read32(0x10).unwrap();
    assert_eq!(timer.read32(0x24).unwrap(), next);
    assert_eq!(flags & 1 != 0, overflow);
    assert_eq!(flags & 2 != 0, matched);
}
