//! RM0468 Rev 3 §§50.2, 50.3.3, 50.4.1–3 and 50.4.5. Time advances in LSI cycles.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::Iwdg;

fn running(pr: u32, reload: u32) -> Iwdg {
    let mut watchdog = Iwdg::default();
    watchdog.write32(0, 0x5555).unwrap();
    watchdog.write32(4, pr).unwrap();
    watchdog.write32(8, reload).unwrap();
    // Start loads 4095. Feed once while the window is fully open to load RLR.
    watchdog.write32(0, 0xcccc).unwrap();
    watchdog.write32(0, 0xaaaa).unwrap();
    watchdog
}

const CYCLES_PER_TICK: [u64; 8] = [4, 8, 16, 32, 64, 128, 256, 256];

#[kani::proof]
#[kani::unwind(4)]
fn exact_lsi_countdown_boundary_resets_only_on_underflow() {
    let pr = kani::any::<u32>() & 7;
    let reload = kani::any::<u32>() & 0xfff;
    let mut watchdog = running(pr, reload);
    let total = (u64::from(reload) + 1) * CYCLES_PER_TICK[pr as usize];
    assert!(!watchdog.advance_lsi_cycles(total - 1));
    assert!(watchdog.advance_lsi_cycles(1));
    assert_eq!(watchdog, Iwdg::default());
    assert!(!watchdog.advance_lsi_cycles(total));
}

#[kani::proof]
#[kani::unwind(4)]
fn window_mode_resets_if_and_only_if_reloaded_above_window() {
    let pr = kani::any::<u32>() & 7;
    let reload = kani::any::<u32>() & 0xfff;
    let window = kani::any::<u32>() & 0xfff;
    let ticks: u32 = kani::any();
    kani::assume(ticks <= reload);
    let divider = CYCLES_PER_TICK[pr as usize];
    let partial = u64::from(kani::any::<u8>());
    kani::assume(partial < divider);

    let mut watchdog = running(pr, reload);
    watchdog.write32(0, 0x5555).unwrap();
    watchdog.write32(0x10, window).unwrap();
    assert!(!watchdog.advance_lsi_cycles(u64::from(ticks) * divider + partial));
    watchdog.write32(0, 0xaaaa).unwrap();
    let early = reload - ticks > window;
    assert_eq!(watchdog.advance_lsi_cycles(0), early);
    if !early {
        let total = (u64::from(reload) + 1) * divider;
        assert!(!watchdog.advance_lsi_cycles(total - 1));
        assert!(watchdog.advance_lsi_cycles(1));
    }
    assert_eq!(watchdog, Iwdg::default());
}
