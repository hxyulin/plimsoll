//! RM0468 Rev 3 §§28.4.5–16, 28.4.23–25, 28.6 and 28.7.2.

use plimsoll::stm32h723::{Adc1, RegisterError};

fn enabled() -> Adc1 {
    let mut a = Adc1::default();
    a.write32(8, 0x1000_0000).unwrap();
    a.write32(8, 0x9000_0000).unwrap();
    assert_eq!(a.read32(8), Ok(0x1000_0000));
    a.write32(8, 0x1000_0001).unwrap();
    a
}

#[test]
fn startup_requires_regulator_power_and_disable_is_a_command() {
    let mut a = Adc1::default();
    for (offset, value) in [
        (0, 0),
        (4, 0),
        (8, 0x2000_0000),
        (12, 0x8000_0000),
        (0x10, 0),
        (0x14, 0),
        (0x18, 0),
        (0x1c, 0),
        (0x30, 0),
        (0x40, 0),
        (0xc0, 0),
        (0x308, 0),
    ] {
        assert_eq!(a.read32(offset), Ok(value));
    }
    let saved = a;
    for value in [1, 2, 4, 5, 0x8000_0000, 0x1000_0001] {
        assert_eq!(a.write32(8, value), Err(RegisterError::State));
        assert_eq!(a, saved);
    }
    a.write32(0x308, 11 << 18).unwrap();
    a.write32(8, 0x1000_0000).unwrap();
    a.write32(8, 0x1000_0001).unwrap();
    assert_eq!(a.read32(0), Ok(0x1001));
    a.write32(0, 1).unwrap();
    a.write32(8, 0x1000_0003).unwrap();
    assert_eq!(a.read32(8), Ok(0x1000_0000));
    a.write32(8, 0x2000_0000).unwrap();
    assert_eq!(a.read32(0), Ok(0));
}

#[test]
fn every_preselected_channel_supplies_its_own_value_and_dr_clears_only_eoc() {
    let mut a = enabled();
    for channel in 0..20 {
        a.set_channel(channel, 65535 - 37 * u16::from(channel))
            .unwrap();
    }
    a.write32(0x1c, 0xfffff).unwrap();
    a.write32(4, 4).unwrap();
    for channel in 0..20 {
        a.write32(0, 15).unwrap();
        a.write32(0x30, channel << 6).unwrap();
        a.write32(8, 0x1000_0005).unwrap();
        assert_eq!(a.read32(8), Ok(0x1000_0005));
        assert!(!a.interrupt_pending());
        a.complete_conversion().unwrap();
        assert!(a.interrupt_pending());
        assert_eq!(a.read32(8), Ok(0x1000_0001));
        assert_eq!(a.read32(0), Ok(0x100e));
        assert_eq!(a.read32(0x40), Ok(65535 - 37 * channel));
        assert_eq!(a.read32(0), Ok(0x100a));
        assert!(!a.interrupt_pending());
    }
}

#[test]
fn all_ranks_must_be_selected_and_only_the_last_rank_sets_eos() {
    let mut a = enabled();
    a.write32(12, 0x8000_0018).unwrap();
    a.write32(0x30, 3 | (19 << 6) | (2 << 12) | (7 << 18) | (1 << 24))
        .unwrap();
    a.write32(0x1c, 0x80084).unwrap();
    let saved = a;
    assert_eq!(a.write32(8, 0x1000_0005), Err(RegisterError::State));
    assert_eq!(a, saved);
    a.write32(0x1c, 0x80086).unwrap();
    a.write32(8, 0x1000_0005).unwrap();
    for channel in [19, 2, 7, 1] {
        a.set_channel(channel, u16::from(channel) << 8).unwrap();
        a.complete_conversion().unwrap();
        assert_eq!(a.read32(0).unwrap() & 8 != 0, channel == 1);
        let saved = a;
        assert_eq!(a.complete_conversion(), Err(RegisterError::State));
        assert_eq!(a, saved);
        assert_eq!(a.read32(0x40), Ok(u32::from(channel) << 4));
    }
    assert_eq!(a.complete_conversion(), Err(RegisterError::State));
}

#[test]
fn invalid_and_busy_writes_leave_inputs_flags_and_sequence_unchanged() {
    let mut a = enabled();
    let saved = a;
    assert!(a.set_channel(20, 1).is_err());
    for (offset, value) in [
        (0, 16),
        (4, 16),
        (8, 0x9000_0001),
        (12, 16),
        (0x14, 1 << 30),
        (0x18, 1 << 31),
        (0x1c, 1 << 20),
        (0x30, 20 << 6),
        (0x30, 4),
        (0x40, 1),
        (0x308, 0),
    ] {
        assert!(a.write32(offset, value).is_err());
        assert_eq!(a, saved);
    }
    a.write32(0x1c, 1).unwrap();
    a.write32(8, 0x1000_0005).unwrap();
    let busy = a;
    for (offset, value) in [
        (8, 0x1000_0003),
        (8, 0x1000_0005),
        (0x1c, 0),
        (4, 1),
        (0x30, 0),
        (12, 0),
    ] {
        assert_eq!(a.write32(offset, value), Err(RegisterError::State));
        assert_eq!(a, busy);
    }
}

#[test]
fn linear_calibration_completes_without_enabling_oversampling_or_differential_inputs() {
    let mut a = Adc1::default();
    a.write32(0x10, 0).unwrap();
    a.write32(0xc0, 0).unwrap();
    a.write32(8, 0x1001_0000).unwrap();
    a.write32(8, 0x9001_0000).unwrap();
    assert_eq!(a.read32(8), Ok(0x1001_0000));

    let saved = a;
    for (offset, value) in [(0x10, 1), (0xc0, 2), (8, 0xd001_0000)] {
        assert_eq!(a.write32(offset, value), Err(RegisterError::Configuration));
        assert_eq!(a, saved);
    }
    a.write32(8, 0x1001_0001).unwrap();
    a.write32(0x10, 0).unwrap();
    assert_eq!(a.write32(0xc0, 0), Err(RegisterError::State));
    a.write32(0x1c, 1).unwrap();
    a.write32(8, 0x1001_0005).unwrap();
    assert_eq!(a.write32(0x10, 0), Err(RegisterError::State));
    assert_eq!(a.read32(8), Ok(0x1001_0005));
}
