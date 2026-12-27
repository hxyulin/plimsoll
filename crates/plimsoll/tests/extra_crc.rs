//! RM0468 Rev 3 §§21.3.3 and 21.4. Check values from the CRC RevEng catalogue.

use plimsoll::stm32h723::{RegisterError, extra::CrcUnit};

#[test]
fn reset_loads_the_programmable_seed_without_touching_the_scratch_word() {
    let mut crc = CrcUnit::default();
    for (offset, value) in [
        (0, u32::MAX),
        (4, 0),
        (8, 0),
        (0x10, u32::MAX),
        (0x14, 0x04c1_1db7),
    ] {
        assert_eq!(crc.read32(offset), Ok(value));
    }
    crc.write32(4, 0xabcd_1234).unwrap();
    crc.write32(0x10, 0x1122_3344).unwrap();
    assert_eq!(crc.read32(0), Ok(0x1122_3344));
    crc.write32(0, 0x1234_5678).unwrap();
    crc.write32(8, 0x81).unwrap();
    assert_eq!(crc.read32(8), Ok(0x80));
    assert_eq!(crc.read32(0), Ok(0x22cc_4488));
    assert_eq!(crc.read32(4), Ok(0xabcd_1234));
}

#[test]
fn the_ascii_check_string_matches_six_standard_remainders() {
    for (cr, pol, seed, xorout, check) in [
        (0, 0x04c1_1db7, u32::MAX, 0, 0x0376_e6e7), // MPEG-2
        (0xa0, 0x04c1_1db7, u32::MAX, u32::MAX, 0xcbf4_3926), // ISO-HDLC
        (0x08, 0x1021, 0xffff, 0, 0x29b1),          // IBM-3740
        (0xa8, 0x8005, 0xffff, 0, 0x4b37),          // MODBUS
        (0x10, 7, 0, 0, 0xf4),                      // SMBUS
        (0x18, 9, 0, 0, 0x75),                      // MMC
    ] {
        let mut crc = CrcUnit::default();
        crc.write32(8, cr).unwrap();
        crc.write32(0x14, pol).unwrap();
        crc.write32(0x10, seed).unwrap();
        for &byte in b"123456789" {
            crc.write8(0, byte).unwrap();
        }
        assert_eq!(crc.read32(0).unwrap() ^ xorout, check);
    }
}

#[test]
fn each_reversal_group_feeds_the_manuals_bit_pattern() {
    for (mode, reversed) in [
        (0x20, 0x58d4_3cb2),
        (0x40, 0xd458_b23c),
        (0x60, 0xb23c_d458),
    ] {
        let mut actual = CrcUnit::default();
        actual.write32(8, mode).unwrap();
        actual.write32(0, 0x1a2b_3c4d).unwrap();
        let mut expected = CrcUnit::default();
        expected.write32(0, reversed).unwrap();
        assert_eq!(actual.read32(0), expected.read32(0));
    }
    let mut crc = CrcUnit::default();
    crc.write32(0, 0x3132_3334).unwrap();
    crc.write16(0, 0x3536).unwrap();
    crc.write16(0, 0x3738).unwrap();
    crc.write8(0, b'9').unwrap();
    assert_eq!(crc.read32(0), Ok(0x0376_e6e7));
}

#[test]
fn malformed_writes_do_not_change_the_running_remainder() {
    let mut crc = CrcUnit::default();
    crc.write32(8, 0x60).unwrap();
    let before = crc;
    assert_eq!(crc.write32(0x14, 0x1020), Err(RegisterError::Configuration));
    assert_eq!(crc.write32(8, 3), Err(RegisterError::Configuration));
    assert_eq!(crc.write16(0, 1), Err(RegisterError::Configuration));
    assert_eq!(crc.write8(1, 1), Err(RegisterError::Access));
    assert_eq!(crc, before);
}
