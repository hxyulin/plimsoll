//! RM0468 Rev 3 §61.5.13 and Bosch M_CAN AN004 v1.0 §2.
//! Check interrupted recovery through the public interface of the actual model.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{
    CanLevel::{Dominant, Recessive},
    FdcanRecovery,
};

#[kani::proof]
fn every_partial_idle_sequence_recovers_at_the_required_boundary() {
    let mut dev = FdcanRecovery::default();
    dev.write32(0x18, 0).unwrap();
    dev.observe_bits(Recessive, 11);
    dev.inject_bus_off().unwrap();
    dev.write32(0x18, 0).unwrap();

    let first = u32::from(kani::any::<u16>());
    kani::assume(first < 1419);
    let gap: u32 = kani::any();
    let last: u32 = kani::any();
    dev.observe_bits(Recessive, first);
    dev.observe_bits(Dominant, gap);
    dev.observe_bits(Recessive, last);

    // With a dominant gap only completed groups still count. Use a wide absolute
    // bit position as a reference for the bounded counter in the implementation.
    let kept = if gap == 0 { first } else { first - first % 11 };
    let progress = u64::from(kept) + u64::from(last);
    let status = dev.read32(0x44).unwrap();
    assert_eq!(status & 0x98, if progress < 1419 { 0x80 } else { 8 });
    assert_eq!(dev.tx_inhibited(), progress < 1420);
}

// RM0468 Rev 3 §§61.4.1, 61.5.34–40. Every consecutive prefix of up to 32 requests.
#[kani::proof]
#[kani::unwind(34)]
fn init_preserves_a_fifo_prefix_and_cce_discards_it_without_changing_layout() {
    use plimsoll::stm32h723::Fdcan1;
    let mut dev = Fdcan1::default();
    let size = u32::from(kani::any::<u8>());
    let count = u32::from(kani::any::<u8>());
    kani::assume(size > 0 && size <= 32 && count <= size);
    let layout = size << 24 | 0x100;
    let pending = ((1u64 << count) - 1) as u32;
    dev.write32(0x4000_a018, 3).unwrap();
    dev.write32(0x4000_a0c0, layout).unwrap();
    dev.write32(0x4000_a018, 0).unwrap();
    dev.write32(0x4000_a0d0, pending).unwrap();
    dev.write32(0x4000_a018, 1).unwrap();
    assert_eq!(dev.read32(0x4000_a0cc).unwrap(), pending);
    dev.write32(0x4000_a018, 3).unwrap();
    assert_eq!(dev.read32(0x4000_a0cc).unwrap(), 0);
    assert_eq!(dev.read32(0x4000_a0c0).unwrap(), layout);
    assert_eq!(dev.read32(0x4000_a0c4).unwrap(), size);
}
