//! RM0468 Rev 3 §§8.5.10, 8.7.30, 8.7.42 and 11.3.10.
//! Select the maximum startup delay for an already running domain.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{GpioDrive, Gpiod};

#[kani::proof]
fn only_a_clocked_preload_drives_an_output_and_reset_releases_it() {
    let elapsed: u32 = kani::any();
    let preload: u16 = kani::any();
    let types: u16 = kani::any();
    let pin: u8 = kani::any();
    kani::assume(pin < 16);

    let mut port = Gpiod::default();
    port.write(0x5802_44e0, &[8, 0, 0, 0]).unwrap();
    port.advance_ahb_clocks(elapsed);
    port.write(0x5802_0c14, &preload.to_le_bytes()).unwrap();
    port.advance_ahb_clocks(2);
    assert_eq!(port.drive(pin), Ok(GpioDrive::Released));

    port.write(0x5802_0c04, &types.to_le_bytes()).unwrap();
    port.write(0x5802_0c00, &[0x55; 4]).unwrap();
    let expected_latch = if elapsed < 2 { 0 } else { preload };
    let mut latch = [0; 2];
    port.read(0x5802_0c14, &mut latch).unwrap();
    assert_eq!(u16::from_le_bytes(latch), expected_latch);

    let expected_drive = match (expected_latch & (1 << pin), types & (1 << pin)) {
        (0, _) => GpioDrive::Low,
        (_, 0) => GpioDrive::High,
        _ => GpioDrive::Released,
    };
    assert_eq!(port.drive(pin), Ok(expected_drive));

    port.write(0x5802_4488, &[8, 0, 0, 0]).unwrap();
    port.write(0x5802_4488, &[0; 4]).unwrap();
    assert_eq!(port.drive(pin), Ok(GpioDrive::Released));
    let mut mode = [0; 4];
    port.read(0x5802_0c00, &mut mode).unwrap();
    assert_eq!(mode, [0xff; 4]);
    port.read(0x5802_0c14, &mut latch).unwrap();
    assert_eq!(latch, [0; 2]);
}
