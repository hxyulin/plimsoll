//! RM0468 Rev 3 §§44.3.1–2, 44.4.5. One unprescaled edge with static registers.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::Tim2;

#[kani::proof]
#[kani::unwind(5)]
fn one_edge_updates_the_counter_and_flags_for_every_valid_upcounter_state() {
    let reload: u32 = kani::any();
    let count: u32 = kani::any();
    let compare: u32 = kani::any();
    let suppress_update: bool = kani::any();
    kani::assume(count <= reload);

    let mut timer = Tim2::default();
    timer.write32(0x2c, reload).unwrap();
    timer.write32(0x34, compare).unwrap();
    timer.write32(0x24, count).unwrap();
    timer
        .write32(0x00, 1 | (u32::from(suppress_update) << 1))
        .unwrap();
    timer.advance_clocks(1);

    let overflow = reload != 0 && count == reload;
    let next = if count == reload { 0 } else { count + 1 };
    let matched = reload != 0 && (compare == next || (overflow && compare > reload));
    let flags = timer.read32(0x10).unwrap();
    assert_eq!(timer.read32(0x24).unwrap(), next);
    assert_eq!(flags & 1 != 0, overflow && !suppress_update);
    assert_eq!(flags & 2 != 0, matched);
}
