//! RM0468 Rev 3 §§51.4.4–9, 51.7.1–5, 51.7.7 and 51.7.16.
//! RTC write-protection key sequence, BCD time/date rollover and RSF shadow-register sync.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{RegisterError, RtcCalendar};

const TR: u32 = 0x00;
const DR: u32 = 0x04;
const CR: u32 = 0x08;
const ISR: u32 = 0x0c;
const PRER: u32 = 0x10;
const WPR: u32 = 0x24;
const SSR: u32 = 0x28;
const TAFCR: u32 = 0x40;

const RSF: u32 = 1 << 5;
const INITF: u32 = 1 << 6;
const INIT: u32 = 1 << 7;
const TAMP1F: u32 = 1 << 13;

fn bcd(v: u32) -> u32 {
    ((v / 10) << 4) | (v % 10)
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        2 if year.is_multiple_of(4) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn unlock(rtc: &mut RtcCalendar) {
    rtc.write32(WPR, 0xca).unwrap();
    rtc.write32(WPR, 0x53).unwrap();
}

#[kani::proof]
#[kani::unwind(34)]
fn wpr_key_sequence_gates_protected_registers_and_exempts_tafcr_and_isr_flags() {
    let key1: u8 = kani::any();
    let key2: u8 = kani::any();
    let cr_val = kani::any::<u32>() & 0x3300;
    let tafcr_val = kani::any::<u32>() & 0x67;

    let mut rtc = RtcCalendar::default();
    rtc.write32(WPR, u32::from(key1)).unwrap();
    rtc.write32(WPR, u32::from(key2)).unwrap();
    assert_eq!(rtc.read32(WPR), Ok(0));

    let unlocked = key1 == 0xca && key2 == 0x53;

    // CR and ISR.INIT are write-protected until the exact 0xCA -> 0x53 sequence completes.
    rtc.write32(CR, cr_val).unwrap();
    assert_eq!(rtc.read32(CR), Ok(if unlocked { cr_val } else { 0 }));

    rtc.write32(ISR, INIT).unwrap();
    assert_eq!(
        rtc.read32(ISR).unwrap() & (INIT | INITF),
        if unlocked { INIT | INITF } else { 0 }
    );

    // TAFCR and clearing TAMP1F in ISR[13:8] are exempt from write protection (§51.4.8).
    rtc.write32(TAFCR, tafcr_val | 1).unwrap();
    assert_eq!(rtc.read32(TAFCR), Ok(tafcr_val | 1));
    rtc.tamper(1).unwrap();
    assert_eq!(rtc.read32(ISR).unwrap() & TAMP1F, TAMP1F);
    // From Unlocked, any third key re-locks; from FirstKey (key2 == 0xCA), 0x53 unlocks.
    let relock_key: u8 = kani::any();
    rtc.write32(WPR, u32::from(relock_key)).unwrap();
    let unlocked_after = key2 == 0xca && relock_key == 0x53;
    let locked_cr = rtc.read32(CR).unwrap();
    rtc.write32(CR, locked_cr ^ 0x100).unwrap();
    assert_eq!(
        rtc.read32(CR),
        Ok(if unlocked_after {
            locked_cr ^ 0x100
        } else {
            locked_cr
        })
    );

    // Clearing TAMP1F still works while locked because ISR[13:8] is exempt.
    rtc.write32(ISR, 0).unwrap();
    assert_eq!(rtc.read32(ISR).unwrap() & TAMP1F, 0);
}

#[kani::proof]
#[kani::unwind(4)]
fn bcd_time_and_date_rollover_is_exact_for_every_valid_calendar_second() {
    let year: u32 = kani::any();
    let month: u32 = kani::any();
    let day: u32 = kani::any();
    let weekday: u32 = kani::any();
    let hour: u32 = kani::any();
    let minute: u32 = kani::any();
    let second: u32 = kani::any();

    kani::assume(year <= 99);
    kani::assume((1..=12).contains(&month));
    let month_days = days_in_month(year, month);
    kani::assume((1..=month_days).contains(&day));
    kani::assume((1..=7).contains(&weekday));
    kani::assume(hour <= 23 && minute <= 59 && second <= 59);

    let mut rtc = RtcCalendar::default();
    unlock(&mut rtc);
    rtc.write32(ISR, INIT).unwrap();
    rtc.write32(PRER, 0).unwrap();
    let init_tr = (bcd(hour) << 16) | (bcd(minute) << 8) | bcd(second);
    let init_dr = (bcd(year) << 16) | (weekday << 13) | (bcd(month) << 8) | bcd(day);
    rtc.write32(TR, init_tr).unwrap();
    rtc.write32(DR, init_dr).unwrap();
    rtc.write32(ISR, 0).unwrap();

    // Advance exactly one calendar second.
    rtc.advance_rtc_clocks(1);

    let mut next_s = second + 1;
    let mut next_m = minute;
    let mut next_h = hour;
    let mut next_d = day;
    let mut next_mo = month;
    let mut next_y = year;
    let mut next_w = weekday;
    if next_s == 60 {
        next_s = 0;
        next_m += 1;
        if next_m == 60 {
            next_m = 0;
            next_h += 1;
            if next_h == 24 {
                next_h = 0;
                next_w = weekday % 7 + 1;
                next_d += 1;
                if next_d > month_days {
                    next_d = 1;
                    next_mo += 1;
                    if next_mo > 12 {
                        next_mo = 1;
                        next_y = (year + 1) % 100;
                    }
                }
            }
        }
    }

    let expected_tr = (bcd(next_h) << 16) | (bcd(next_m) << 8) | bcd(next_s);
    let expected_dr = (bcd(next_y) << 16) | (next_w << 13) | (bcd(next_mo) << 8) | bcd(next_d);
    assert_eq!(rtc.read32(TR), Ok(expected_tr));
    assert_eq!(rtc.read32(DR), Ok(expected_dr));
}

#[kani::proof]
#[kani::unwind(4)]
fn rsf_sync_and_shadow_freeze_preserve_consistent_midnight_snapshots() {
    let mut rtc = RtcCalendar::default();
    unlock(&mut rtc);
    rtc.write32(ISR, INIT).unwrap();
    rtc.write32(PRER, 0).unwrap();

    // Invalid non-leap Feb 29 is rejected atomically.
    let before_dr = rtc.read32(DR).unwrap();
    let before_tr = rtc.read32(TR).unwrap();
    let before_isr = rtc.read32(ISR).unwrap();
    assert_eq!(
        rtc.write32(DR, (bcd(23) << 16) | (3 << 13) | (bcd(2) << 8) | bcd(29)),
        Err(RegisterError::Configuration)
    );
    assert_eq!(rtc.read32(DR), Ok(before_dr));
    assert_eq!(rtc.read32(TR), Ok(before_tr));
    assert_eq!(rtc.read32(ISR), Ok(before_isr));

    // Program 2024-12-31 (Tuesday = 2) 23:59:59.
    let tr_before = (bcd(23) << 16) | (bcd(59) << 8) | bcd(59);
    let dr_before = (bcd(24) << 16) | (2 << 13) | (bcd(12) << 8) | bcd(31);
    let tr_after = 0;
    let dr_after = (bcd(25) << 16) | (3 << 13) | (bcd(1) << 8) | bcd(1);
    rtc.write32(TR, tr_before).unwrap();
    rtc.write32(DR, dr_before).unwrap();
    rtc.write32(ISR, 0).unwrap();

    // RSF is clear immediately after leaving INIT and remains clear on 0 clocks.
    assert_eq!(rtc.read32(ISR).unwrap() & RSF, 0);
    rtc.advance_rtc_clocks(0);
    assert_eq!(rtc.read32(ISR).unwrap() & RSF, 0);

    // Shadow freeze across midnight: SSR freezes TR+DR; TR freezes DR; DR releases both.
    let freeze_via_ssr: bool = kani::any();
    if freeze_via_ssr {
        let _ = rtc.read32(SSR).unwrap();
    } else {
        assert_eq!(rtc.read32(TR), Ok(tr_before));
    }

    rtc.advance_rtc_clocks(1);
    assert_eq!(rtc.read32(ISR).unwrap() & RSF, RSF);
    if freeze_via_ssr {
        assert_eq!(rtc.read32(TR), Ok(tr_before));
    }
    // DR returns the frozen pre-midnight date and releases the shadow lock.
    assert_eq!(rtc.read32(DR), Ok(dr_before));
    assert_eq!(rtc.read32(TR), Ok(tr_after));
    assert_eq!(rtc.read32(DR), Ok(dr_after));

    // Locked write-0 to ISR cannot clear RSF; unlocked write-0 clears RSF cleanly.
    rtc.write32(WPR, 0xff).unwrap();
    rtc.write32(ISR, 0).unwrap();
    assert_eq!(rtc.read32(ISR).unwrap() & RSF, RSF);

    unlock(&mut rtc);
    rtc.write32(ISR, 0).unwrap();
    assert_eq!(rtc.read32(ISR).unwrap() & RSF, 0);
}
