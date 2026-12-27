//! RM0468 Rev 3 §§6.8.1, 8.4.6, 8.7.47 and 51.7.20.

use plimsoll::stm32h723::{Rcc, RegisterError, ResetCause, RtcBackup};

#[test]
fn every_word_survives_a_warm_reset_while_write_protection_returns() {
    let mut r = Rcc::new(0);
    let mut b = RtcBackup::default();
    r.write32(0x400, 0xf000_c100).unwrap();
    assert_eq!(r.read32(0x400), Ok(0xf000_c100));
    for i in 0..32 {
        assert_eq!(b.read32(0x50 + 4 * i, &r), Ok(0));
        b.write32(0x50 + 4 * i, u32::MAX - i, &r).unwrap();
    }
    r.warm_reset(ResetCause::Software);
    for i in 0..32 {
        b.write32(0x50 + 4 * i, 0, &r).unwrap();
        assert_eq!(b.read32(0x50 + 4 * i, &r), Ok(u32::MAX - i));
    }
    b.backup_domain_reset();
    assert_eq!(b, RtcBackup::default());
}

#[test]
fn a_gated_clock_or_an_invalid_address_rejects_access_without_losing_data() {
    let mut r = Rcc::new(0);
    let mut b = RtcBackup::default();
    r.write16(0x400, 0xc100).unwrap();
    b.write32(0xcc, 42, &r).unwrap();
    for offset in [0x4c, 0x51, 0xca, 0xd0, u32::MAX] {
        assert_eq!(b.read32(offset, &r), Err(RegisterError::Access));
        assert_eq!(b.write32(offset, 9, &r), Err(RegisterError::Access));
    }
    r.write32(0x154, 0).unwrap();
    assert_eq!(b.read32(0xcc, &r), Err(RegisterError::State));
    assert_eq!(b.write32(0xcc, 1, &r), Err(RegisterError::State));
    r.write32(0xf4, 65536).unwrap();
    assert_eq!(b.read32(0xcc, &r), Ok(42));
}
