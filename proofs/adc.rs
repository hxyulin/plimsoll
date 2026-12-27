//! RM0468 Rev 3 §§28.4.5–16, 28.4.23–25 and 28.6. ADC1 regular software conversions.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{Adc1, RegisterError};

fn enabled() -> Adc1 {
    let mut adc = Adc1::default();
    adc.write32(8, 0x1000_0000).unwrap(); // ADVREGEN
    adc.write32(8, 0x1000_0001).unwrap(); // ADEN
    adc
}

#[kani::proof]
#[kani::unwind(5)]
fn pcsel_preselection_is_enforced_for_every_rank_and_resolution_shifts_msbs() {
    let channel: u8 = kani::any();
    let pcsel_set: bool = kani::any();
    let raw: u16 = kani::any();
    let resolution: u32 = kani::any();
    kani::assume(channel < 20 && resolution <= 4);
    // §28.6.4 allows two encodings each for 14 and 12 bits. Only 111 selects 8 bits.
    let res = match resolution {
        1 | 2 if kani::any::<bool>() => resolution + 4,
        4 => 7,
        _ => resolution,
    };
    let pcsel = kani::any::<u32>() & 0xfffff;
    kani::assume((pcsel & (1 << channel) != 0) == pcsel_set);

    let mut adc = enabled();
    adc.set_channel(channel, raw).unwrap();
    adc.write32(0x0c, 0x8000_0000 | res << 2).unwrap();
    adc.write32(0x1c, pcsel).unwrap();
    adc.write32(0x30, u32::from(channel) << 6).unwrap();
    let start = adc.write32(8, 0x1000_0005);
    assert_eq!(start.is_ok(), pcsel_set);
    assert_eq!(adc.read32(8).unwrap() & 4 != 0, pcsel_set);
    if !pcsel_set {
        assert_eq!(adc.complete_conversion(), Err(RegisterError::State));
        return;
    }

    assert_eq!(adc.read32(0).unwrap() & 12, 0);
    adc.complete_conversion().unwrap();
    assert_eq!(adc.read32(8).unwrap() & 4, 0);
    assert_eq!(adc.read32(0).unwrap() & 12, 12); // EOC and EOS
    assert_eq!(
        adc.read32(0x40).unwrap(),
        u32::from(raw) >> (2 * resolution)
    );
    assert_eq!(adc.read32(0).unwrap() & 12, 8); // EOS alone
}

#[kani::proof]
#[kani::unwind(5)]
fn start_requires_every_used_rank_and_ignores_unused_ranks() {
    let [a, b, c, d]: [u8; 4] = kani::any();
    kani::assume(a < 20 && b < 20 && c < 20 && d < 20);
    let last = kani::any::<u32>() & 3;
    let pcsel = kani::any::<u32>() & 0xfffff;
    let ranks = u32::from(a) << 6 | u32::from(b) << 12 | u32::from(c) << 18 | u32::from(d) << 24;
    let required = match last {
        0 => 1 << a,
        1 => 1 << a | 1 << b,
        2 => 1 << a | 1 << b | 1 << c,
        _ => 1 << a | 1 << b | 1 << c | 1 << d,
    };
    let mut adc = enabled();
    adc.write32(0x1c, pcsel).unwrap();
    adc.write32(0x30, ranks | last).unwrap();
    assert_eq!(
        adc.write32(8, 0x1000_0005).is_ok(),
        pcsel & required == required
    );
}

#[kani::proof]
#[kani::unwind(41)] // Equality compares the 40 bytes of channel samples.
fn invalid_or_busy_writes_are_atomic() {
    let mut adc = enabled();
    let idle = adc;
    assert_eq!(adc.write32(0x0c, 4 << 2), Err(RegisterError::Configuration));
    assert_eq!(adc, idle);

    adc.write32(0x1c, 1).unwrap();
    adc.write32(8, 0x1000_0005).unwrap();
    let busy = adc;
    let offset: u32 = kani::any();
    kani::assume(matches!(
        offset,
        4 | 8 | 0x0c | 0x14 | 0x18 | 0x1c | 0x30 | 0x308
    ));
    assert!(adc.write32(offset, kani::any()).is_err());
    assert_eq!(adc, busy);
}
