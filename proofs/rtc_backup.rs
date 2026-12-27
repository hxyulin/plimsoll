//! RM0468 Rev 3 §§6.8.1, 8.4.6, 8.7.47 and 51.7.20. The caller retains RTC across reset.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{Rcc, RegisterError, ResetCause, RtcBackup};

#[kani::proof]
#[kani::unwind(34)]
fn dbp_gates_all_32_backup_registers_and_warm_reset_retains_them() {
    let mut rcc = Rcc::new(0);
    let mut backup = RtcBackup::default();
    rcc.write32(0x400, 0xc100).unwrap();
    let mut words = [0u32; 32];
    for i in 0..32 {
        words[i] = kani::any();
        backup.write32(0x50 + 4 * i as u32, words[i], &rcc).unwrap();
    }

    let index = kani::any::<u32>() & 31;
    let payload = kani::any();
    let dbp: bool = kani::any();
    rcc.write32(0x400, 0xc000 | (u32::from(dbp) << 8)).unwrap();
    assert_eq!(rcc.read32(0xf4).unwrap() & (1 << 16), 1 << 16);
    backup.write32(0x50 + 4 * index, payload, &rcc).unwrap();
    if dbp {
        words[index as usize] = payload;
    }

    // An independent observer covers both the written word and every other word.
    let observer = kani::any::<u32>() & 31;
    let offset = 0x50 + 4 * observer;
    let expected = words[observer as usize];
    assert_eq!(backup.read32(offset, &rcc), Ok(expected));
    rcc.warm_reset(ResetCause::Software);
    assert_eq!(backup.read32(offset, &rcc), Ok(expected));
    assert_eq!(rcc.read32(0x400).unwrap() & (1 << 8), 0);
    backup.backup_domain_reset();
    assert_eq!(backup.read32(offset, &rcc), Ok(0));
}

#[kani::proof]
fn disabled_rtc_clock_rejects_reads_and_writes_without_losing_the_word() {
    let mut rcc = Rcc::new(0);
    let mut backup = RtcBackup::default();
    let offset = 0x50 + 4 * (kani::any::<u32>() & 31);
    let payload = kani::any();
    rcc.write32(0x400, 0xc100).unwrap();
    backup.write32(offset, payload, &rcc).unwrap();
    rcc.write32(0xf4, 0).unwrap();
    assert_eq!(backup.read32(offset, &rcc), Err(RegisterError::State));
    assert_eq!(
        backup.write32(offset, kani::any(), &rcc),
        Err(RegisterError::State)
    );
    rcc.write32(0xf4, 1 << 16).unwrap();
    assert_eq!(backup.read32(offset, &rcc), Ok(payload));
}
