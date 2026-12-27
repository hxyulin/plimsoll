//! RM0468 Rev 3 §§4.3.8 (Table 16), 6.8.6, 8.7.2, 8.7.6 and 8.7.10.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{Rcc, RegisterError};

#[kani::proof]
#[kani::unwind(4)]
fn running_pll_locks_source_and_own_divm_while_allowing_other_divms() {
    const FIELDS: u32 = 0x03f3_f3f3;
    let initial = kani::any::<u32>() & FIELDS;
    let write = kani::any::<u32>() & FIELDS;
    let enabled = kani::any::<u32>() & 0x1500_0000;
    kani::assume(enabled != 0 && initial & 3 != 3);

    let mut locked = 3;
    for (on, divm) in [(1 << 24, 0x3f0), (1 << 26, 0x3f000), (1 << 28, 0x3f00000)] {
        if enabled & on != 0 {
            kani::assume(initial & divm != 0);
            locked |= divm;
        }
    }

    let mut rcc = Rcc::new(24_000_000);
    let oscillators = 1 | (1 << 7) | (1 << 16);
    rcc.write32(0, oscillators).unwrap();
    rcc.write32(0x28, initial).unwrap();
    rcc.write32(0, oscillators | enabled).unwrap();
    assert_eq!(rcc.read32(0).unwrap() & 0x1500_0000, enabled);
    rcc.write32(0x28, write).unwrap();
    let actual = rcc.read32(0x28).unwrap();
    assert_eq!(actual & locked, initial & locked);
    assert_eq!(actual & !locked, write & !locked);
}

#[kani::proof]
fn flash_acr_check_matches_rm0468_table_16_across_vos_and_hclk() {
    let vos = kani::any::<usize>() & 3;
    let hclk_hz: u32 = kani::any();
    let acr = kani::any::<u32>() & 0x3f;

    // Inject HCLK via HSE with unity dividers. Divide 1 Hz by two for rounded zero.
    let mut rcc = Rcc::new(hclk_hz.max(1));
    rcc.write32(0x40c, 2).unwrap();
    rcc.write32(0x418, [0, 3, 2, 1][vos] << 14).unwrap();
    rcc.write32(0, 0x10001).unwrap();
    if hclk_hz == 0 {
        rcc.write32(0x18, 8).unwrap();
    }
    rcc.write32(0x10, 2).unwrap();
    assert_eq!(rcc.hclk_hz(), u64::from(hclk_hz));
    assert_eq!(usize::from(rcc.vos_level()), vos);

    // Table 16, p. 161. Each row gives inclusive MHz ceilings for delay codes 0..=3.
    let limits = [
        [70, 140, 210, 275],
        [67, 133, 200, 200],
        [50, 100, 150, 150],
        [35, 70, 85, 85],
    ][vos];
    let latency = (acr & 15) as usize;
    let wrhighfreq = (acr >> 4) as usize;
    let max_hz = limits[latency.min(wrhighfreq)] * 1_000_000u32;
    let expected = if hclk_hz <= max_hz {
        Ok(())
    } else {
        Err(RegisterError::State)
    };
    assert_eq!(rcc.check_flash_acr(acr), expected);
}

#[kani::proof]
fn manual_ready_blocks_system_clock_switch_until_complete_ready() {
    let (enable, sw, hz) = if kani::any() {
        (1 << 16, 2, 24_000_000)
    } else {
        (1 << 7, 1, 4_000_000)
    };
    let mut rcc = Rcc::new(24_000_000);
    rcc.set_manual_ready(true);
    rcc.write32(0x40c, 2).unwrap();
    rcc.write32(0, 1 | enable).unwrap();
    assert_eq!(rcc.read32(0).unwrap() & (enable << 1), 0);
    assert_eq!(rcc.write32(0x10, sw), Err(RegisterError::State));
    assert_eq!(rcc.read32(0x10).unwrap() & 0x3f, 0);
    assert_eq!(rcc.sysclk_hz(), 64_000_000);

    rcc.complete_ready();
    assert_ne!(rcc.read32(0).unwrap() & (enable << 1), 0);
    rcc.write32(0x10, sw).unwrap();
    assert_eq!(rcc.read32(0x10).unwrap() & 0x3f, sw | (sw << 3));
    assert_eq!(rcc.sysclk_hz(), hz);
}
