//! STM32H723. RM0468 Rev 3 Table 7, §§8.5.10, 8.7.30, 8.7.42 and 11.4.
use plimsoll::stm32h723::{GpioDrive, Gpiod, RegisterError};

fn read(port: &Gpiod, addr: u32) -> u32 {
    let mut buf = [0; 4];
    port.read(addr, &mut buf).unwrap();
    u32::from_le_bytes(buf)
}

fn running() -> Gpiod {
    let mut port = Gpiod::default();
    port.write(0x5802_44e0, &8_u32.to_le_bytes()).unwrap();
    port.advance_ahb_clocks(2);
    port
}

#[test]
fn reads_before_the_first_clock_are_invalid_and_writes_have_no_effect() {
    let mut port = Gpiod::default();
    assert_eq!(read(&port, 0x5802_44e0), 0);
    assert_eq!(read(&port, 0x5802_4488), 0);
    for tick in 0..=2 {
        let mut sentinel = [0xab; 4];
        assert_eq!(
            port.read(0x5802_0c00, &mut sentinel),
            Err(RegisterError::State)
        );
        assert_eq!(sentinel, [0xab; 4]);
        port.write(0x5802_0c18, &[1, 2, 0, 0]).unwrap();
        port.write(0x5802_0c00, &[0; 4]).unwrap();
        // The first write enables the clock. Rewriting through the alias must not restart it.
        port.write(0x5802_4540, &8_u32.to_le_bytes()).unwrap();
        assert_eq!(read(&port, 0x5802_44e0), 8);
        if tick != 0 {
            port.advance_ahb_clocks(1);
        }
    }
    assert_eq!(read(&port, 0x5802_0c14), 0);
    assert_eq!(read(&port, 0x5802_0c00), u32::MAX);
}

#[test]
fn gating_retains_configuration_but_a_reset_restores_every_register() {
    let mut port = running();
    let state = [
        (0x5802_0c00, 0x5555_5555_u32),
        (0x5802_0c04, 0x4081),
        (0x5802_0c08, 0x0301_abcd),
        (0x5802_0c0c, 0x9005_0001),
        (0x5802_0c14, 0x500a),
        (0x5802_0c20, 0x0020_0012),
        (0x5802_0c24, 0x0202_0111),
    ];
    for (addr, word) in state {
        port.write(addr, &word.to_le_bytes()).unwrap();
    }
    port.write(0x5802_4540, &[0; 4]).unwrap();
    port.advance_ahb_clocks(u32::MAX);
    assert_eq!(port.drive(1), Ok(GpioDrive::High));
    port.write(0x5802_0c14, &[0, 0]).unwrap();
    port.write(0x5802_44e0, &[8, 0, 0, 0]).unwrap();
    port.advance_ahb_clocks(1);
    assert_eq!(
        port.read(0x5802_0c14, &mut [0; 4]),
        Err(RegisterError::State)
    );
    port.advance_ahb_clocks(u32::MAX);
    for (addr, word) in state {
        assert_eq!(read(&port, addr), word);
    }

    port.write(0x5802_4488, &[8, 0, 0, 0]).unwrap();
    assert_eq!(read(&port, 0x5802_4488), 8);
    assert_eq!(read(&port, 0x5802_4540), 8);
    assert_eq!(port.write(0x5802_0c14, &[1]), Err(RegisterError::State));
    assert_eq!(
        port.read(0x5802_0c14, &mut [0; 4]),
        Err(RegisterError::State)
    );
    port.write(0x5802_4488, &[0; 4]).unwrap();
    for (addr, _) in state {
        assert_eq!(
            read(&port, addr),
            if addr == 0x5802_0c00 { u32::MAX } else { 0 }
        );
    }
}

#[test]
fn every_pin_distinguishes_preload_push_pull_open_drain_and_alternate_mode() {
    // RM0468 Rev 3 §§11.3.9–10, 12–13. Observe only the GPIO output buffer.
    for pin in 0..16 {
        let mut port = running();
        let mask = 1_u32 << pin;
        let shift = 2 * pin;
        port.write(0x5802_0c18, &mask.to_le_bytes()).unwrap();
        assert_eq!(port.drive(pin), Ok(GpioDrive::Released));
        port.write(0x5802_0c00, &(1_u32 << shift).to_le_bytes())
            .unwrap();
        assert_eq!(port.drive(pin), Ok(GpioDrive::High));
        port.write(0x5802_0c04, &mask.to_le_bytes()).unwrap();
        assert_eq!(port.drive(pin), Ok(GpioDrive::Released));
        port.write(0x5802_0c1a, &(mask as u16).to_le_bytes())
            .unwrap();
        assert_eq!(port.drive(pin), Ok(GpioDrive::Low));
        port.write(0x5802_0c00, &[0; 4]).unwrap();
        assert_eq!(port.drive(pin), Ok(GpioDrive::Released));
        port.write(0x5802_0c00, &(2_u32 << shift).to_le_bytes())
            .unwrap();
        assert_eq!(port.drive(pin), Err(RegisterError::State));
    }
}

#[test]
fn subword_writes_change_only_the_addressed_lanes() {
    let mut port = running();
    port.write(0x5802_0c01, &[0x51]).unwrap();
    port.write(0x5802_0c02, &[0xaa, 0x45]).unwrap();
    assert_eq!(read(&port, 0x5802_0c00), 0x45aa_51ff);
    port.write(0x5802_0c20, &[0x12, 0x43, 0xed, 0xf5]).unwrap();
    port.write(0x5802_0c21, &[0xf0]).unwrap();
    let mut high = [0; 2];
    port.read(0x5802_0c22, &mut high).unwrap();
    assert_eq!(high, [0xed, 0xf5]);
    assert_eq!(read(&port, 0x5802_0c20), 0xf5ed_f012);
}

#[test]
fn rejected_transactions_leave_the_clock_and_port_unchanged() {
    let mut port = running();
    let original = port;
    for (address, bytes) in [
        (0x5802_44e0, &[8_u8][..]),
        (0x5802_44e0, &[0x10, 0, 0, 0]),
        (0x5802_4488, &[9, 0, 0, 0]),
        (0x5802_0c0c, &[0x30]),
        (0x5802_0c0f, &[0xc0]),
        (0x5802_0c04, &[0, 0, 1, 0]),
        (0x5802_0c07, &[1]),
        (0x5802_0c01, &[0, 0]),
        (0x5802_0c08, &[0, 1, 2]),
        (0x5802_0c10, &[4]),
        (0x5802_0c1c, &[1, 0, 1, 0]),
        (0x5802_1000, &[0; 4]),
        (u32::MAX, &[0xff]),
    ] {
        assert!(port.write(address, bytes).is_err(), "{address:#x}");
        assert_eq!(port, original);
    }
    assert_eq!(port.drive(16), Err(RegisterError::Access));
}
