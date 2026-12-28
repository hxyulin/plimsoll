//! ISO 11898-1:2015 §§10.9.7–8 and 12.1.4.2 and RM0468 Rev 3 §§61.5.12–13.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{CanId, CanLevel, FdcanBank};

fn identifier() -> CanId {
    if kani::any() {
        CanId::Standard(kani::any::<u16>() & 0x7ff)
    } else {
        CanId::Extended(kani::any::<u32>() & 0x1fff_ffff)
    }
}

fn arbitration_bits(id: CanId) -> u32 {
    match id {
        // Pad after the dominant RTR and IDE bits in a standard data frame.
        CanId::Standard(id) => u32::from(id) << 20,
        // SRR and IDE are recessive in extended data frames.
        CanId::Extended(id) => (id >> 18) << 20 | 3 << 18 | (id & 0x3ffff),
    }
}

#[kani::proof]
fn identifier_order_agrees_with_the_wire_and_is_strict_and_total() {
    let a = identifier();
    let b = identifier();
    let c = identifier();
    assert_eq!(a.cmp(&b), arbitration_bits(a).cmp(&arbitration_bits(b)));
    assert_eq!(a.partial_cmp(&b), Some(a.cmp(&b)));
    assert!(a == b || a < b || b < a);
    assert_eq!(a.cmp(&b).is_eq(), a == b);
    assert!(!(a < b && b < a));
    assert!(a >= b || b >= c || a < c);
    let extended = kani::any::<u32>() & 0x1fff_ffff;
    assert!(CanId::Standard((extended >> 18) as u16) < CanId::Extended(extended));
}

#[kani::proof]
#[kani::unwind(18)]
fn missing_ack_preserves_the_passive_ceiling_and_retries_from_any_tec_up_to_128() {
    let initial = u32::from(kani::any::<u8>());
    kani::assume(initial <= 128);
    let mut dev = FdcanBank::default();
    dev.write32(0x4000_a018, 3).unwrap();
    dev.write32(0x4000_a0c0, 1 << 16).unwrap();
    dev.write32(0x4000_a018, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 11).unwrap();
    dev.write32(0x4000_a0d0, 1).unwrap();

    let failures = initial.div_ceil(8);
    for _ in 0..failures {
        dev.tx_ack_error(1).unwrap();
    }
    for _ in initial..failures * 8 {
        assert!(dev.arbitrate_wire(1, None).unwrap().is_some());
        dev.write32(0x4000_a0d0, 1).unwrap();
    }
    assert_eq!(dev.read32(0x4000_a040).unwrap() & 255, initial);

    dev.tx_ack_error(1).unwrap();
    let tec = dev.read32(0x4000_a040).unwrap() & 255;
    assert_eq!(tec, (initial + 8).min(128));
    assert!(tec <= 128);
    let status = dev.read32(0x4000_a044).unwrap();
    assert_eq!(status & 0xa7, if tec == 128 { 0x23 } else { 3 });
    assert_eq!(dev.read32(0x4000_a018).unwrap() & 1, 0);
    assert_eq!(dev.read32(0x4000_a0cc).unwrap(), 1);
}
