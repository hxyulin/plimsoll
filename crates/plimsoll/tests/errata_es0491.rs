//! ES0491 Rev 9 STM32H723VG Rev Z errata & silicon-verified register guardrail tests.

use plimsoll::stm32h723::{MpuAccess, RegisterError, RxEvent, Spi, Stm32h723};

#[test]
fn es0491_2_21_3_and_2_21_4_spi_txp_irq_while_disabled_and_crcsize_guard() {
    let mut spi = Spi::new(|b| b);
    // ES0491 Rev 9 §2.21.3: TXP is set and asserts an interrupt even with SPE == 0.
    assert_eq!(spi.read32(0x14).unwrap() & 2, 2);
    assert!(!spi.interrupt_pending());
    spi.write32(0x10, 2).unwrap(); // IER.TXPIE = 1
    assert!(spi.interrupt_pending());
    spi.write32(0x10, 0).unwrap();
    assert!(!spi.interrupt_pending());

    // ES0491 Rev 9 §2.21.4: CFG1.CRCSIZE < 7 with CRCEN = 0 is rejected.
    assert_eq!(spi.read32(0x08).unwrap() >> 16 & 0x1f, 7);
    assert_eq!(
        spi.write32(0x08, 0x0000_0007),
        Err(RegisterError::Configuration)
    );
    assert_eq!(
        spi.write32(0x08, 0x0006_0007),
        Err(RegisterError::Configuration)
    );
    assert_eq!(spi.write32(0x08, 0x0007_0007), Ok(()));
}

#[test]
fn es0491_2_22_2_and_2_22_3_fdcan_mixed_fifo_dar_cancel_and_mon_txbar() {
    let mut soc = Stm32h723::default();
    soc.write32(0x5802_44ec, 1 << 8).unwrap(); // APB1HENR.FDCANEN
    let base = 0x4000_a000;
    soc.write32(base + 0x18, 1).unwrap();
    soc.write32(base + 0x18, 3).unwrap();
    // Mixed dedicated buffer (NDTB=1) + TX FIFO (TFQS=2, TFQM=0) triggers §2.22.2 hazard.
    soc.write32(base + 0xc0, (2 << 24) | (1 << 16) | 0x180)
        .unwrap();
    assert!(soc.fdcan.mixed_tx_fifo_erratum_active(1).unwrap());
    // Pure TX FIFO (NDTB=0) clears the §2.22.2 hazard.
    soc.write32(base + 0xc0, (2 << 24) | 0x180).unwrap();
    assert!(!soc.fdcan.mixed_tx_fifo_erratum_active(1).unwrap());

    // Pure Bus Monitoring mode (MON = 1, TEST.LBCK = 0) ignores TXBAR (verified on Rev Z).
    soc.write32(base + 0x18, 3 | (1 << 6) | (1 << 5)).unwrap(); // INIT | CCE | DAR | MON
    soc.write32(base + 0xc0, (2 << 16) | 0x180).unwrap();
    soc.write32(base + 0xe4, 1).unwrap(); // TXBCIE bit 0
    soc.write32(base + 0x18, (1 << 6) | (1 << 5)).unwrap();
    soc.write32(base + 0xd0, 1).unwrap();
    assert_eq!(soc.read32(base + 0xcc).unwrap(), 0);

    // Normal DAR mode: arm buffer 0, inject ES0491 §2.22.3 stuck arbitration loss, cancel via TXBCR.
    soc.write32(base + 0x18, (1 << 6) | (1 << 5) | 1).unwrap();
    soc.write32(base + 0x18, (1 << 6) | (1 << 5) | 3).unwrap();
    soc.write32(base + 0x18, (1 << 6) | 3).unwrap(); // DAR = 1, MON = 0
    soc.write32(base + 0x18, 1 << 6).unwrap();
    soc.fdcan
        .observe_bits(1, plimsoll::stm32h723::CanLevel::Recessive, 11)
        .unwrap();
    soc.write32(0x4000_ad80, 0x101 << 18).unwrap();
    soc.write32(0x4000_ad84, 4 << 16).unwrap();
    soc.write32(base + 0xd0, 1).unwrap();
    assert_eq!(soc.fdcan.inject_dar_arbitration_loss(1).unwrap(), 0);
    assert_eq!(soc.read32(base + 0xcc).unwrap(), 1); // still stuck in TXBRP
    soc.write32(base + 0xd4, 1).unwrap(); // software timeout -> TXBCR abort
    assert_eq!(soc.read32(base + 0xcc).unwrap(), 0);
    assert_eq!(soc.read32(base + 0xdc).unwrap(), 1); // TXBCF set
    assert_ne!(soc.read32(base + 0x50).unwrap() & (1 << 10), 0); // IR.TCF set
}

#[test]
fn es0491_2_19_4_and_2_19_5_usart_abren_and_onebit_noise_flag() {
    let mut soc = Stm32h723::default();
    soc.write32(0x5802_44e8, 1 << 18).unwrap(); // USART3EN
    let base = 0x4000_4800;
    soc.write32(base + 0x04, 1 << 20).unwrap(); // CR2.ABREN = 1 while UE == 0
    soc.write32(base + 0x08, 1 << 11).unwrap(); // CR3.ONEBIT = 1 while UE == 0
    soc.write32(base + 0x0c, 0x100).unwrap();
    soc.write32(base, 0x0d).unwrap(); // UE | RE | TE
    // ES0491 Rev 9 §2.19.4: clearing ABREN (or changing CR3.ONEBIT) while active is rejected.
    assert_eq!(soc.write32(base + 0x04, 0), Err(RegisterError::State));
    assert_eq!(soc.write32(base + 0x08, 0), Err(RegisterError::State));
    // ES0491 Rev 9 §2.19.5: START-bit noise still sets ISR.NE even with CR3.ONEBIT = 1.
    soc.serial.input(base, RxEvent::Noise).unwrap();
    assert_eq!(soc.read32(base + 0x1c).unwrap() & 4, 4);
}

#[test]
fn es0491_2_1_1_mpu_external_ram_guard_and_crs_cfgr_write_protection() {
    let mut soc = Stm32h723::default();
    assert!(!soc.system.mpu.speculative_external_ram_guarded());

    // Enabling PRIVDEFENA without External RAM guards leaves 0x6000_0000..0x9fff_ffff cacheable.
    soc.write32(0xe000_ed94, 5).unwrap();
    assert!(!soc.system.mpu.speculative_external_ram_guarded());

    // Guard 0x6000_0000 and 0x8000_0000 (512 MiB each, XN=1, AP=000, Strongly-Ordered).
    let guard_rasr = (1 << 28) | (28 << 1) | 1;
    soc.write32(0xe000_ed94, 0).unwrap();
    soc.write32(0xe000_ed98, 2).unwrap();
    soc.write32(0xe000_ed9c, 0x6000_0000).unwrap();
    soc.write32(0xe000_eda0, guard_rasr).unwrap();
    soc.write32(0xe000_ed98, 3).unwrap();
    soc.write32(0xe000_ed9c, 0x8000_0000).unwrap();
    soc.write32(0xe000_eda0, guard_rasr).unwrap();
    soc.write32(0xe000_ed94, 5).unwrap();
    assert!(soc.system.mpu.speculative_external_ram_guarded());
    assert!(!soc.system.mpu.allows(0x9000_0000, MpuAccess::Read, true));

    // RM0468 §9.8.2 (verified on Rev Z): CRS.CFGR is writable when CEN=0, ignored when CEN=1.
    soc.write32(0x5802_44ec, 1 << 1).unwrap(); // CRSEN
    soc.write32(0x4000_8404, 0x2022_bb70).unwrap();
    assert_eq!(soc.read32(0x4000_8404).unwrap(), 0x2022_bb70);
    soc.write32(0x4000_8400, 0x2060).unwrap(); // CEN = 1
    soc.write32(0x4000_8404, 0x2022_bb7f).unwrap();
    assert_eq!(soc.read32(0x4000_8404).unwrap(), 0x2022_bb70);
}
