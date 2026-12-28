//! RM0468 Rev 3 §§6.8, 8.4.4 and 8.7. Tables 52, 53 and 61–70.

use plimsoll::stm32h723::{PwmTimerKind::*, Rcc, RegisterError, ResetCause};

#[test]
fn startup_uses_hsi_and_exposes_reset_values_through_both_aliases() {
    let r = Rcc::new(25_000_000);
    for (offset, value) in [
        (0, 5),
        (0x10, 0),
        (0x18, 0),
        (0x1c, 0),
        (0x20, 0),
        (0x28, 0x0202_0200),
        (0x2c, 0x01ff_0000),
        (0x30, 0x0101_0280),
        (0x38, 0x0101_0280),
        (0x40, 0x0101_0280),
        (0x4c, 0),
        (0x50, 0),
        (0x54, 0),
        (0x58, 0),
        (0x70, 0),
        (0x100, 0x0603_8023),
        (0x160, 0x0603_8023),
        (0xd0, 0xfa0000),
        (0x130, 0xfa0000),
        (0x400, 0xf000_c000),
        (0x404, 0x4000),
        (0x40c, 0x46),
        (0x418, 0x4000),
    ] {
        assert_eq!(r.read32(offset), Ok(value));
    }
    assert_eq!(r.sysclk_hz(), 64_000_000);
    assert_eq!(r.hclk_hz(), 64_000_000);
    assert_eq!(r.fdcan_ker_hz(), 0);
    assert_eq!(r.usb_ker_hz(), 0);
}

#[test]
fn each_bus_has_separate_reset_bits_and_one_shared_enable_latch() {
    let mut r = Rcc::new(0);
    for (reset, enable, bit) in [
        (0x7c, 0xd4, 14),
        (0x80, 0xd8, 5),
        (0x84, 0xdc, 6),
        (0x88, 0xe0, 3),
        (0x8c, 0xe4, 3),
        (0x90, 0xe8, 6),
        (0x94, 0xec, 8),
        (0x98, 0xf0, 0),
        (0x9c, 0xf4, 1),
    ] {
        assert_eq!(r.read32(reset), Ok(0));
        assert_eq!(r.read32(enable), Ok(if enable == 0xf4 { 65536 } else { 0 }));
        r.write32(enable + 0x60, 1 << bit).unwrap();
        r.write32(reset, 1 << bit).unwrap();
        assert_eq!(r.read32(enable), Ok(1 << bit));
        r.write32(enable, 0).unwrap();
        assert_eq!(r.read32(enable + 0x60), Ok(0));
        assert_eq!(r.read32(reset), Ok(1 << bit));
    }
}

#[test]
fn an_enabled_pll_locks_the_common_source_and_only_its_own_divider() {
    for i in 0..3 {
        let mut r = Rcc::new(24_000_000);
        r.write32(0x28, 0x00c0_c0c2).unwrap();
        let enable = 0x10001 | (1 << (24 + 2 * i));
        let off = r;
        assert_eq!(r.write32(0, enable), Err(RegisterError::State));
        assert_eq!(r, off);
        r.write32(0, 0x10001).unwrap();
        r.write32(0, enable).unwrap();
        r.write32(0x28, 0).unwrap();
        assert_eq!(r.read32(0x28), Ok(2 | (12 << (4 + 8 * i))));
        let saved = r;
        for (offset, value) in [(0x30 + 8 * i, 99), (0x2c, 0), (0, enable & !0x10000)] {
            assert_eq!(r.write32(offset, value), Err(RegisterError::State));
            assert_eq!(r, saved);
        }
        r.write32(0, 1).unwrap();
        r.write32(0x28, 3).unwrap();
        assert_eq!(r.read32(0x28), Ok(3));
    }
}

#[test]
fn three_independent_integer_plls_drive_the_system_can_and_usb() {
    // A 25 MHz crystal divided by 5 gives 5 MHz to each VCO.
    let mut r = Rcc::new(25_000_000);
    for (offset, value) in [
        (0x40c, 2),
        (0x418, 0),
        (0, 0x10001),
        (0x28, 0x0050_5052),
        (0x30, 99),
        (0x38, 95 | (5 << 16)),
        (0x40, 95 | (9 << 16)),
        (0x2c, 0x0091_0888),
        (0, 0x1501_0001),
        (0x18, 8),
        (0x1c, 0x640),
        (0x50, 2 << 28),
        (0x54, 2 << 20),
        (0x10, 3),
    ] {
        r.write32(offset, value).unwrap();
    }
    assert_eq!(r.read32(0x10), Ok(0x1b));
    assert_eq!(r.read32(0).unwrap() & 0x3f03_0000, 0x3f03_0000);
    assert_eq!(r.sysclk_hz(), 500_000_000);
    assert_eq!(r.hclk_hz(), 250_000_000);
    assert_eq!(r.pclk1_hz(), 125_000_000);
    assert_eq!(r.pclk2_hz(), 31_250_000);
    assert_eq!(r.tim_ker_hz(Tim12), 250_000_000);
    assert_eq!(r.tim_ker_hz(Tim1), 62_500_000);
    r.write32(0x10, 0x8003).unwrap();
    assert_eq!(r.tim_ker_hz(Tim1), 125_000_000);
    assert_eq!(r.fdcan_ker_hz(), 80_000_000);
    assert_eq!(r.usb_ker_hz(), 48_000_000);
    r.write32(0x54, 3 << 20).unwrap();
    assert_eq!(r.usb_ker_hz(), 0);
    r.write32(0, 0x1501_1001).unwrap();
    assert_eq!(r.usb_ker_hz(), 48_000_000);
    r.write32(0x50, 0).unwrap();
    assert_eq!(r.fdcan_ker_hz(), 25_000_000);
}

#[test]
fn internal_sources_and_both_ahb_dividers_feed_the_timer_clock() {
    let mut r = Rcc::new(0);
    r.write32(0x40c, 2).unwrap();
    r.write32(0, 0x89).unwrap();
    assert_eq!(r.sysclk_hz(), 32_000_000);
    r.write32(0x10, 1).unwrap();
    assert_eq!(r.sysclk_hz(), 4_000_000);
    r.write32(0x18, 0x80c).unwrap();
    assert_eq!(r.hclk_hz(), 31_250);
    r.write32(0x18, 0).unwrap();
    for (i, divisor) in [1, 1, 1, 1, 2, 4, 8, 16].into_iter().enumerate() {
        r.write32(0x1c, (i as u32) * 0x110).unwrap();
        for (timpre, multiplier) in [(0, 2), (0x8000, 4)] {
            r.write32(0x10, 1 | timpre).unwrap();
            for kind in [Tim1, Tim3, Tim5, Tim12] {
                assert_eq!(
                    r.tim_ker_hz(kind),
                    (4_000_000 / divisor * multiplier).min(4_000_000)
                );
            }
        }
    }
}

#[test]
fn a_system_reset_retains_the_supply_and_accumulates_causes_until_rmvf() {
    let mut r = Rcc::new(16_000_000);
    r.write16(0x132, 1).unwrap();
    r.write16(0x40c, 0x42).unwrap();
    r.write16(0x40e, 0x100).unwrap();
    assert_eq!(r.read32(0x40c), Ok(0x0500_0042));
    assert_eq!(r.read32(0x404), Ok(0x6000));
    r.write32(0x418, 0).unwrap();
    assert_eq!(r.read32(0x404), Ok(0x2000));
    r.write32(0xe8, 0x80).unwrap();
    r.warm_reset(ResetCause::IndependentWatchdog);
    assert_eq!(r.read32(0x130), Ok(0x0442_0000));
    assert_eq!(r.read32(0xe8), Ok(0));
    assert_eq!(r.read32(0x418), Ok(0x6000));
    assert_eq!(r.read32(0x40c), Ok(0x0500_0042));
    r.warm_reset(ResetCause::Software);
    assert_eq!(r.read32(0xd0), Ok(0x0542_0000));
    r.write32(0xd0, 0x0543_0000).unwrap();
    assert_eq!(r.read32(0x130), Ok(0));
}

#[test]
fn invalid_clock_changes_and_offsets_preserve_all_registers() {
    let mut r = Rcc::new(0);
    let saved = r;
    for (offset, value) in [
        (0, 1 << 16),
        (0x10, 3),
        (0x10, 4),
        (0x18, 128),
        (0x1c, 1),
        (0x20, 128),
        (0x28, 4),
        (0x2c, 1),
        (0x30, 2),
        (0x30, 0x410),
        (0x40, 1 << 31),
        (0x4c, 3 << 28),
        (0x50, 3 << 28),
        (0x54, 6),
        (0x58, 7 << 28),
        (0x80, 4),
        (0xdc, 8),
        (0xe0, 256),
        (0x130, 1),
        (0x400, 2),
        (0x404, 0),
        (0x40c, 0),
        (0x418, 0),
        (0x19, 0),
        (0x34, 0),
    ] {
        assert!(r.write32(offset, value).is_err(), "{offset:x}");
        assert_eq!(r, saved);
    }
    r.write32(0x28, 0).unwrap();
    assert_eq!(r.write32(0, 0x0100_0001), Err(RegisterError::State));
}

#[test]
fn the_supply_must_be_configured_before_switching_and_a_disabled_output_cannot_drive_sysclk() {
    let mut r = Rcc::new(16_000_000);
    r.write32(0, 0x10001).unwrap();
    let before = r;
    assert_eq!(r.write32(0x10, 2), Err(RegisterError::State));
    assert_eq!(r.write32(0, 0x10009), Err(RegisterError::State));
    assert_eq!(r.write32(0x400, 0), Err(RegisterError::Configuration));
    assert_eq!(r, before);
    r.write32(0x40c, 2).unwrap();
    r.write32(0x10, 2).unwrap();
    r.write32(0x28, 0x42).unwrap();
    r.write32(0x2c, 0x20008).unwrap();
    r.write32(0x30, 119 | (9 << 16)).unwrap();
    r.write32(0, 0x0101_0000).unwrap();
    r.write32(0x54, 1 << 20).unwrap();
    r.write32(0x50, 1 << 28).unwrap();
    assert_eq!(r.usb_ker_hz(), 48_000_000);
    assert_eq!(r.fdcan_ker_hz(), 48_000_000);
    assert_eq!(r.write32(0x10, 3), Err(RegisterError::State));
    assert_eq!(r.sysclk_hz(), 16_000_000);
}

#[test]
fn flash_latency_and_pll_bounds_follow_rm0468_tables() {
    let mut r = Rcc::new(24_000_000);
    // Reset defaults: VOS3, 64 MHz HCLK (> 35 MHz, <= 70 MHz) -> requires LATENCY>=1, WRHIGHFREQ>=1.
    assert_eq!(r.vos_level(), 3);
    assert_eq!(r.check_flash_acr(0x00), Err(RegisterError::State));
    assert_eq!(r.check_flash_acr(0x11), Ok(()));
    assert_eq!(r.check_flash_acr(0x37), Ok(()));

    // VOS3 boundary checks from RM0468 Table 16 (p. 161): 35 / 70 / 85 MHz.
    let mut v3_40 = Rcc::new(40_000_000);
    v3_40.write32(0x40c, 2).unwrap();
    v3_40.write32(0, 0x10001).unwrap();
    v3_40.write32(0x10, 2).unwrap();
    assert_eq!(v3_40.check_flash_acr(0x00), Err(RegisterError::State));
    assert_eq!(v3_40.check_flash_acr(0x11), Ok(()));

    let mut v3_80 = Rcc::new(80_000_000);
    v3_80.write32(0x40c, 2).unwrap();
    v3_80.write32(0, 0x10001).unwrap();
    v3_80.write32(0x10, 2).unwrap();
    assert_eq!(v3_80.check_flash_acr(0x11), Err(RegisterError::State));
    assert_eq!(v3_80.check_flash_acr(0x22), Ok(()));

    // DM-MC02-style 520 MHz SYSCLK / 260 MHz HCLK at VOS0 (24 MHz HSE / 3 * 65 = 520 MHz).
    r.write32(0x40c, 2).unwrap(); // LDOEN
    r.write32(0x418, 0).unwrap(); // VOS0
    assert_eq!(r.vos_level(), 0);
    r.write32(0, 0x10001).unwrap(); // HSEON
    r.write32(0x28, 0x0000_0032).unwrap(); // HSE, DIVM1=3 (ref = 8 MHz)
    r.write32(0x2c, 0x0001_0008).unwrap(); // PLL1P enabled, RGE=2 (4..=8 MHz), wide VCO
    r.write32(0x30, 64).unwrap(); // DIVN1=65 (VCO = 520 MHz), DIVP1=1
    assert_eq!(r.check_pll_bounds(0), Ok(()));
    r.write32(0, 0x0101_0001).unwrap(); // PLL1ON
    r.write32(0x18, 8).unwrap(); // HPRE = /2 -> HCLK = 260 MHz
    r.write32(0x10, 3).unwrap(); // SW = PLL1
    assert_eq!(r.hclk_hz(), 260_000_000);

    // RM0468 Table 16 VOS0 at 260 MHz (> 210 MHz) requires LATENCY >= 3 and WRHIGHFREQ >= 3.
    assert_eq!(r.check_flash_acr(0x33), Ok(()));
    assert_eq!(r.check_flash_acr(0x23), Err(RegisterError::State));
    assert_eq!(r.check_flash_acr(0x32), Err(RegisterError::State));
    assert_eq!(r.check_flash_acr(0x22), Err(RegisterError::State));

    // Wrong PLL1RGE (expecting 1..=2 MHz while ref is 8 MHz) fails bounds check.
    r.write32(0x10, 0).unwrap(); // back to HSI
    r.write32(0, 0x10001).unwrap(); // PLL1 off
    r.write32(0x2c, 0x0001_0000).unwrap(); // RGE=0 (1..=2 MHz)
    assert_eq!(r.check_pll_bounds(0), Err(RegisterError::Configuration));
    // Medium VCO (150..=420 MHz) rejects 520 MHz VCO.
    r.write32(0x2c, 0x0001_000a).unwrap(); // RGE=2, VCOSEL=1 (medium)
    assert_eq!(r.check_pll_bounds(0), Err(RegisterError::Configuration));
}

#[test]
fn manual_ready_withholds_ready_flags_until_explicit_completion() {
    let mut r = Rcc::new(25_000_000);
    r.set_manual_ready(true);
    r.write32(0x40c, 2).unwrap();
    r.write32(0, 0x10001).unwrap(); // HSEON, HSERDY not set yet
    assert_eq!(r.read32(0).unwrap() & (1 << 17), 0);
    assert_eq!(r.write32(0x10, 2), Err(RegisterError::State));
    r.complete_ready();
    assert_ne!(r.read32(0).unwrap() & (1 << 17), 0);
    r.write32(0x10, 2).unwrap();
    assert_eq!(r.sysclk_hz(), 25_000_000);
}

#[test]
fn backup_domain_writes_require_dbp_and_bdrst_releases_the_rtc_clock_selection() {
    let mut r = Rcc::new(0);
    assert_eq!(r.write32(0x70, 0x8101), Err(RegisterError::State));
    assert_eq!(r.bdcr(), 0);

    r.write16(0x400, 0xc100).unwrap();
    r.set_manual_ready(true);
    r.write32(0x70, 0x811d).unwrap(); // RTCEN, RTCSEL=LSE, LSEDRV=3, bypass and enabled.
    assert_eq!(r.read16(0x70), Ok(0x811d));
    assert_eq!(r.write32(0x70, 0x813d), Err(RegisterError::State));
    r.complete_ready();
    assert_eq!(r.bdcr(), 0x811f);
    r.write32(0x70, 0x813f).unwrap();
    assert_eq!(r.write32(0x70, 0x823f), Err(RegisterError::State));
    assert_eq!(r.write32(0x70, 0x813b), Err(RegisterError::State));

    r.warm_reset(ResetCause::Software);
    assert_eq!(r.bdcr(), 0x813f);
    assert_eq!(r.write16(0x72, 1), Err(RegisterError::State));
    r.write16(0x400, 0xc100).unwrap();
    r.write16(0x72, 1).unwrap();
    assert_eq!(r.read32(0x70), Ok(0x10000));
    r.write16(0x72, 0).unwrap();
    r.write32(0x70, 0x8200).unwrap();
    assert_eq!(r.bdcr(), 0x8200);
}

#[test]
fn cpu1_and_global_ahb1_sleep_gates_share_one_register() {
    let mut r = Rcc::new(0);
    r.write32(0x100, 0x0200_0021).unwrap();
    assert_eq!(r.read32(0x160), Ok(0x0200_0021));
    r.write32(0x160, 0).unwrap();
    assert_eq!(r.read32(0x100), Ok(0));
    assert_eq!(r.write32(0x160, 4), Err(RegisterError::Configuration));
    assert_eq!(r.read32(0x160), Ok(0));
}
