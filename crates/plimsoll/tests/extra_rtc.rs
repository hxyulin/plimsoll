//! RM0468 Rev 3 §§51.4.4–9, 51.4.15, 51.6 and 51.7. Serialized events per ES0491 Rev 9 §2.17.

use plimsoll::stm32h723::{Rcc, RegisterError, extra::RtcCalendar};

fn unlock(rtc: &mut RtcCalendar) {
    rtc.write32(0x24, 0xca).unwrap();
    rtc.write32(0x24, 0x53).unwrap();
}

fn running(time: u32, date: u32) -> RtcCalendar {
    let mut rtc = RtcCalendar::default();
    unlock(&mut rtc);
    rtc.write32(12, 0x80).unwrap();
    rtc.write32(16, 3).unwrap();
    rtc.write32(16, 0x0001_0003).unwrap();
    rtc.write32(0, time).unwrap();
    rtc.write32(4, date).unwrap();
    rtc.write32(12, 0).unwrap();
    rtc
}

#[test]
fn only_the_ordered_key_pair_allows_initialization_and_the_calendar_stops_in_init() {
    let mut rtc = RtcCalendar::default();
    for (reg, reset) in [
        (0, 0),
        (4, 0x2101),
        (8, 0),
        (12, 7),
        (16, 0x007f_00ff),
        (28, 0),
        (32, 0),
        (36, 0),
        (40, 0),
        (64, 0),
    ] {
        assert_eq!(rtc.read32(reg), Ok(reset));
    }
    for key in [0x53, 0xca, 0xff, 0x53] {
        rtc.write32(36, key).unwrap();
        rtc.write32(12, 128).unwrap();
        assert_eq!(rtc.read32(12), Ok(7));
    }
    unlock(&mut rtc);
    rtc.write32(12, 128).unwrap();
    assert_eq!(rtc.read32(12), Ok(0xc4));
    rtc.advance_rtc_clocks(65536);
    assert_eq!(rtc.read32(0), Ok(0));
    rtc.write32(12, 0).unwrap();
    rtc.write32(36, 0xff).unwrap();
    rtc.write32(12, 128).unwrap();
    rtc.advance_rtc_clocks(32767);
    assert_eq!(rtc.read32(12), Ok(0x27));
    assert_eq!(rtc.read32(0), Ok(0));
    rtc.advance_rtc_clocks(1);
    assert_eq!(rtc.read32(0), Ok(1));
}

#[test]
fn midnight_carries_through_leap_days_months_weekdays_and_the_two_digit_year() {
    for (before, after) in [
        (0x246228, 0x248229),
        (0x248229, 0x24a301),
        (0x234228, 0x236301),
        (0x00e228, 0x002229),
        (0x24e430, 0x242501),
        (0x99f231, 0x002101),
    ] {
        let mut rtc = running(0x235959, before);
        rtc.advance_rtc_clocks(7);
        assert_eq!(rtc.read32(0x28), Ok(0));
        assert_eq!(rtc.read32(0), Ok(0x235959));
        assert_eq!(rtc.read32(4), Ok(before));
        rtc.advance_rtc_clocks(1);
        assert_eq!(rtc.read32(0x28), Ok(3));
        assert_eq!(rtc.read32(0), Ok(0));
        assert_eq!(rtc.read32(4), Ok(after));
    }
}

#[test]
fn reading_subseconds_holds_time_and_date_until_the_date_read() {
    let mut rtc = running(0x235959, 0x246228);
    rtc.advance_rtc_clocks(2);
    assert_eq!(rtc.read32(40), Ok(2));
    rtc.advance_rtc_clocks(6);
    assert_eq!(rtc.read32(0), Ok(0x235959));
    assert_eq!(rtc.read32(4), Ok(0x246228));
    assert_eq!(rtc.read32(0), Ok(0));
    assert_eq!(rtc.read32(4), Ok(0x248229));
    rtc.write32(12, 0).unwrap();
    assert_eq!(rtc.read32(12), Ok(0x17));
    rtc.advance_rtc_clocks(1);
    assert_eq!(rtc.read32(12), Ok(0x37));
}

#[test]
fn both_alarms_latch_across_midnight_and_share_a_masked_irq() {
    assert_eq!(RtcCalendar::ALARM_IRQ, 41);
    let mut rtc = running(0x235958, 0x246228);
    rtc.write32(28, 0x2900_0000).unwrap();
    rtc.write32(32, 0x4480_8001).unwrap();
    rtc.write32(8, 0x1300).unwrap();
    assert_eq!(rtc.write32(28, 0x8080_8080), Err(RegisterError::State));
    rtc.advance_rtc_clocks(8 * 4);
    assert_eq!(rtc.read32(12), Ok(0x334));
    assert!(rtc.alarm_interrupt_pending());
    rtc.write32(12, 0x220).unwrap();
    assert!(!rtc.alarm_interrupt_pending());
    rtc.write32(8, 0x2300).unwrap();
    assert!(rtc.alarm_interrupt_pending());
    rtc.write32(36, 0xff).unwrap();
    rtc.write32(12, 0x20).unwrap();
    assert!(!rtc.alarm_interrupt_pending());
    rtc.advance_rtc_clocks(8 * 59);
    assert!(rtc.alarm_interrupt_pending());
}

#[test]
fn fully_masked_alarms_reassert_on_each_second_and_bulk_advances_preserve_phase() {
    let mut rtc = running(0x123456, 0x242101);
    rtc.write32(28, 0x8080_8080).unwrap();
    rtc.write32(8, 0x1100).unwrap();
    rtc.advance_rtc_clocks(8);
    assert!(rtc.alarm_interrupt_pending());
    rtc.write32(12, 0).unwrap();
    rtc.advance_rtc_clocks(7);
    assert!(!rtc.alarm_interrupt_pending());
    rtc.advance_rtc_clocks(1);
    assert!(rtc.alarm_interrupt_pending());
    let mut split = rtc;
    rtc.advance_rtc_clocks(u64::MAX);
    split.advance_rtc_clocks(u64::MAX - 1234567);
    split.advance_rtc_clocks(1234567);
    assert_eq!(rtc, split);
}

#[test]
fn tamper_holds_every_backup_word_in_reset_until_the_last_flag_clears() {
    assert_eq!(RtcCalendar::TAMPER_IRQ, 2);
    let mut rcc = Rcc::new(0);
    rcc.write16(0x400, 0xc100).unwrap();
    let mut rtc = RtcCalendar::default();
    for offset in (0x50..=0xcc).step_by(4) {
        rtc.write_backup(offset, offset, &rcc).unwrap();
    }
    rtc.tamper(1).unwrap();
    assert_eq!(rtc.read_backup(0xcc, &rcc), Ok(0xcc));
    rtc.write32(0x40, 0x25).unwrap();
    rtc.tamper(1).unwrap();
    assert!(rtc.tamper_interrupt_pending());
    for offset in (0x50..=0xcc).step_by(4) {
        assert_eq!(rtc.read_backup(offset, &rcc), Ok(0));
    }
    rtc.tamper(3).unwrap();
    assert_eq!(rtc.read32(12), Ok(0xa007));
    rtc.write32(12, 0x8000).unwrap();
    rtc.write_backup(0x50, 42, &rcc).unwrap();
    assert_eq!(rtc.read_backup(0x50, &rcc), Ok(0));
    unlock(&mut rtc);
    rtc.write32(12, 0).unwrap();
    assert!(!rtc.tamper_interrupt_pending());
    rtc.write_backup(0x50, 42, &rcc).unwrap();
    assert_eq!(rtc.read_backup(0x50, &rcc), Ok(42));
}

#[test]
fn invalid_bcd_reserved_bits_and_nonexistent_tamper_inputs_are_atomic() {
    let mut rtc = running(0x123456, 0x246228);
    assert_eq!(rtc.write32(0, 0), Err(RegisterError::State));
    rtc.write32(12, 128).unwrap();
    let before = rtc;
    for (reg, value) in [
        (0, 0x240000),
        (0, 0x126000),
        (0, 0x00001a),
        (4, 0x232229),
        (4, 0x240101),
        (4, 0x242031),
        (16, 0x8000),
        (28, 0x80808060),
        (32, 0x48808080),
    ] {
        assert_eq!(rtc.write32(reg, value), Err(RegisterError::Configuration));
    }
    assert_eq!(rtc.tamper(2), Err(RegisterError::Configuration));
    assert_eq!(rtc.read32(0x18), Err(RegisterError::Access));
    assert_eq!(rtc, before);
}
