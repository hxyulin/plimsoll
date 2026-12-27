//! RM0468 Rev 3 §§61.4.1, 61.5.6–7, 61.5.13 and 61.5.15. Bosch M_CAN AN004 §2.

use plimsoll::stm32h723::{
    CanLevel::{Dominant, Recessive},
    FdcanRecovery,
};

fn idle() -> FdcanRecovery {
    let mut dev = FdcanRecovery::default();
    dev.write32(0x18, 0).unwrap();
    dev.observe_bits(Recessive, 11);
    dev
}

#[test]
fn initialization_uses_the_programmed_nominal_timing_and_needs_an_unbroken_idle_sequence() {
    let mut dev = FdcanRecovery::default();
    assert_eq!(dev.read32(0x18).unwrap(), 1);
    assert_eq!(dev.read32(0x1c).unwrap(), 0x0600_0a03);
    assert_eq!(dev.read32(0x44).unwrap(), 0x707);
    assert_eq!(dev.read32(0x50).unwrap(), 0);
    // Prescaler 10, 1+11+4 time quanta. At 80 MHz this is 500 kbit/s.
    assert!(dev.write32(0x1c, 0x0609_0a03).is_err());
    dev.write32(0x18, 3).unwrap();
    dev.write32(0x1c, 0x0609_0a03).unwrap();
    assert_eq!(dev.nominal_bit_clocks(), 160);
    dev.observe_bits(Recessive, 11);
    dev.write32(0x18, 0).unwrap();
    assert_eq!(dev.read32(0x18).unwrap(), 0);
    dev.observe_bits(Recessive, 10);
    dev.observe_bits(Dominant, 1);
    dev.observe_bits(Recessive, 10);
    assert_eq!(dev.read32(0x44).unwrap() & 0x18, 0);
    dev.observe_bits(Recessive, 1);
    assert_eq!(dev.read32(0x44).unwrap() & 0x18, 8);
    assert!(!dev.tx_inhibited());
    assert!(dev.write32(0x1c, 0x0604_0a03).is_err());
}

#[test]
fn bus_off_holds_init_until_software_releases_it_and_reports_both_status_edges() {
    let mut dev = idle();
    dev.inject_bus_off().unwrap();
    assert_eq!(dev.read32(0x18).unwrap(), 1);
    assert_ne!(dev.read32(0x50).unwrap() & (1 << 25), 0);
    dev.write32(0x50, u32::MAX).unwrap();
    dev.observe_bits(Recessive, u32::MAX);
    assert_eq!(dev.read32(0x44).unwrap() & 0x98, 0x80);
    dev.write32(0x18, 3).unwrap();
    dev.write32(0x18, 1).unwrap();
    dev.write32(0x18, 0).unwrap();
    dev.observe_bits(Recessive, 10);
    assert_eq!(dev.read32(0x50).unwrap(), 0);
    dev.observe_bits(Recessive, 1);
    assert_eq!(dev.read32(0x44).unwrap() & 7, 5);
    assert_eq!(dev.read32(0x44).unwrap() & 7, 7); // PSR resets LEC to NoChange on read
    assert_eq!(dev.read32(0x50).unwrap(), 1 << 27);
    dev.observe_bits(Recessive, 128 * 11 - 1);
    assert_eq!(dev.read32(0x44).unwrap() & 0x98, 0x80);
    dev.observe_bits(Recessive, 1);
    assert_eq!(dev.read32(0x44).unwrap() & 0x98, 8);
    assert!(dev.tx_inhibited()); // AN004 requires one more idle bit before transmission.
    dev.observe_bits(Recessive, 1);
    assert!(!dev.tx_inhibited());
    dev.write32(0x50, 1 << 27).unwrap();
    assert_ne!(dev.read32(0x50).unwrap() & (1 << 25), 0);
}

#[test]
fn a_dominant_sample_discards_only_the_partial_run_at_every_recovery_position() {
    // One reference step for each nominal bus bit, independent of batched arithmetic.
    for position in 0..1419 {
        let mut dev = idle();
        dev.inject_bus_off().unwrap();
        dev.write32(0x18, 0).unwrap();
        dev.observe_bits(Recessive, position);
        dev.observe_bits(Dominant, 1);
        let mut groups = 0;
        let mut run = 0;
        for _ in 0..position {
            run += 1;
            if run == 11 {
                groups += 1;
                run = 0;
            }
        }
        // After the dominant sample, the next group starts at zero.
        let until_idle = (129 - groups) * 11;
        dev.observe_bits(Recessive, until_idle - 1);
        assert_eq!(
            dev.read32(0x44).unwrap() & 0x80,
            0x80,
            "position {position}"
        );
        dev.observe_bits(Recessive, 1);
        assert_eq!(dev.read32(0x44).unwrap() & 0x80, 0, "position {position}");
        dev.observe_bits(Recessive, u32::MAX);
        assert!(!dev.tx_inhibited());
    }
}

#[test]
fn unsupported_modes_and_an_init_restart_cannot_silently_shorten_recovery() {
    let mut dev = FdcanRecovery::default();
    assert!(dev.inject_bus_off().is_err());
    dev.write32(0x18, 3).unwrap();
    let before = dev;
    for (offset, value) in [
        (0x18, 0x2003),
        (0x18, 0x43),
        (0xc0, 0x0301_0000),
        (0x1c, 0x80),
    ] {
        assert!(dev.write32(offset, value).is_err());
        assert_eq!(dev, before);
    }
    let mut dev = idle();
    dev.inject_bus_off().unwrap();
    dev.write32(0x18, 0).unwrap();
    dev.observe_bits(Recessive, 110);
    let before = dev;
    assert!(dev.write32(0x18, 1).is_err());
    assert_eq!(dev, before);
    dev.write32(0x18, 0).unwrap();
    dev.observe_bits(Recessive, 119 * 11);
    assert_eq!(dev.read32(0x44).unwrap() & 0x80, 0);
}

#[test]
fn a_long_idle_interval_finishes_both_synchronization_and_the_transmit_hold() {
    let mut dev = FdcanRecovery::default();
    dev.write32(0x18, 0).unwrap();
    dev.observe_bits(Recessive, 10);
    dev.observe_bits(Dominant, 0);
    dev.observe_bits(Recessive, u32::MAX);
    dev.inject_bus_off().unwrap();
    dev.write32(0x18, 0).unwrap();
    dev.observe_bits(Recessive, 1418);
    dev.observe_bits(Recessive, u32::MAX);
    assert!(!dev.tx_inhibited());
}

#[test]
fn nominal_bit_timing_enforces_the_quanta_range_and_jump_width() {
    let mut dev = FdcanRecovery::default();
    dev.write32(0x18, 3).unwrap();
    dev.write32(0x1c, 0x0000_0100).unwrap(); // 1 clock per quantum, 1 + 2 + 1 quanta.
    assert_eq!(dev.nominal_bit_clocks(), 4);
    dev.write32(0x1c, 0x01ff_4d01).unwrap(); // 512 clocks, 1 + 78 + 2 quanta.
    assert_eq!(dev.nominal_bit_clocks(), 41472);
    let before = dev;
    for invalid in [0, 0x01ff_4e01, 0x0200_0100] {
        assert!(dev.write32(0x1c, invalid).is_err());
        assert_eq!(dev, before);
    }
}
