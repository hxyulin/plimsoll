//! RM0468 Rev 3 §53.5.20. One 8N1 character or two contiguous characters.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::UsartTx;

#[kani::proof]
#[kani::unwind(4)]
fn every_sample_matches_the_frame_bits_and_driver_enable_window() {
    let lead = u32::from(kani::any::<u8>() & 31);
    let tail = u32::from(kani::any::<u8>() & 31);
    let over8: bool = kani::any();
    let active_low: bool = kani::any();
    let queued: bool = kani::any();
    let first: u8 = kani::any();
    let second: u8 = kani::any();
    let sample: u32 = kani::any();

    let mut uart = UsartTx::default();
    uart.write32(8, (1 << 14) | (u32::from(active_low) << 15))
        .unwrap();
    let control = 9 | (u32::from(over8) << 15) | (tail << 16) | (lead << 21);
    uart.write32(0, control).unwrap();
    uart.write32(0x28, first.into()).unwrap();
    if queued {
        uart.write32(0x28, second.into()).unwrap();
    }
    uart.advance_samples(sample);

    // Place both frames on a single timeline, LSB first, with a low start and high stop.
    let width = if over8 { 8 } else { 16 };
    let end = lead + width * if queued { 20 } else { 10 };
    let bits = (1 << 19) | (u32::from(second) << 11) | (1 << 9) | (u32::from(first) << 1);
    let tx_high = sample < lead || sample >= end || bits & (1 << ((sample - lead) / width)) != 0;
    assert_eq!(uart.tx_high(), Some(tx_high));
    assert_eq!(uart.de_high(), Some((sample < end + tail) ^ active_low));
}
