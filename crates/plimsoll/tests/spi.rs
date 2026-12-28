//! STM32H723 RM0468 Rev 3 §§55.11–12. ES0491 Rev 9 §2.21.3 covers disabled TXP.
use plimsoll::stm32h723::{
    RegisterError::{Access, Configuration, State},
    Spi,
};

#[test]
fn every_divider_requires_eight_complete_sck_periods_after_start() {
    for (mbr, clocks) in [16, 32, 64, 128, 256, 512, 1024, 2048]
        .into_iter()
        .enumerate()
    {
        let mut spi = Spi::new(u8::reverse_bits);
        assert_eq!(spi.read32(8), Ok(0x70007));
        assert_eq!(spi.read32(0x14), Ok(0x1002));
        spi.write32(8, 0x70007 | (mbr as u32) << 28).unwrap();
        spi.write32(12, 0x0340_0000).unwrap();
        spi.write32(0, 1).unwrap();
        spi.write8(0x20, 0x32).unwrap();
        spi.advance_kernel_clocks(u32::MAX);
        assert_eq!(spi.read8(0x30), Err(State));
        spi.write32(0, 0x201).unwrap();
        spi.advance_kernel_clocks(clocks - 1);
        assert_eq!(spi.read32(0x14), Ok(2));
        spi.advance_kernel_clocks(1);
        assert_eq!(spi.read32(0x14), Ok(0x3007));
        assert_eq!(spi.read8(0x30), Ok(0x4c));
        assert_eq!(spi.read8(0x30), Err(State));
        spi.write8(0x20, 42).unwrap();
        spi.advance_kernel_clocks(clocks);
        spi.write32(0, 0).unwrap();
        assert_eq!(spi.read32(0x14), Ok(0x1002));
    }
}

#[test]
fn filling_a_finite_transfer_masks_tx_requests_before_the_last_frame_finishes() {
    let mut spi = Spi::new(|b| b);
    spi.write32(12, 1 << 22).unwrap();
    spi.write32(4, 2).unwrap();
    spi.write32(0x10, 0x1f).unwrap();
    spi.write32(0, 0x201).unwrap();
    spi.write8(0x20, 1).unwrap();
    spi.write8(0x20, 2).unwrap();
    assert_eq!(spi.write8(0x20, 3), Err(State));
    assert_eq!(spi.read32(0x10), Ok(0x19));
    spi.advance_kernel_clocks(31);
    assert_eq!(spi.read32(0x14), Ok(0x12017));
    spi.advance_kernel_clocks(1);
    assert_eq!(spi.read32(0), Ok(1));
    assert_eq!(spi.read32(0x14), Ok(0x501f));
    spi.write32(0x18, 8).unwrap();
    assert_eq!(spi.read32(0x14), Ok(0x4017));
    spi.write32(0x18, 16).unwrap();
    assert_eq!(spi.read8(0x30), Ok(1));
    assert_eq!(spi.read8(0x30), Ok(2));
    assert!(!spi.interrupt_pending());
}

#[test]
fn the_sixteenth_byte_fills_the_fifo_and_overrun_preserves_earlier_frames() {
    let mut spi = Spi::new(|b| b);
    spi.write32(0x10, 2).unwrap();
    assert!(spi.interrupt_pending());
    spi.write32(12, 1 << 22).unwrap();
    spi.write32(0, 0x201).unwrap();
    for b in 0..16 {
        spi.write8(0x20, b).unwrap();
    }
    assert_eq!(spi.write8(0x20, 16), Err(State));
    assert!(!spi.interrupt_pending());
    spi.advance_kernel_clocks(256);
    spi.write8(0x20, 16).unwrap();
    spi.advance_kernel_clocks(u32::MAX);
    assert_eq!(spi.read32(0x14), Ok(0x9047));
    spi.write32(0x18, 64).unwrap();
    assert_eq!(spi.read32(0x14), Ok(0x9007));
    for b in 0..16 {
        assert_eq!(spi.read8(0x30), Ok(b));
    }
}

#[test]
fn bad_modes_widths_and_live_configuration_do_not_change_a_queued_byte() {
    let mut spi = Spi::new(|b| b);
    assert_eq!(spi.write32(8, 0x7000f), Err(Configuration));
    assert_eq!(spi.write32(8, 7), Err(Configuration));
    assert_eq!(spi.write32(12, 0), Err(Configuration));
    assert_eq!(spi.write8(0x20, 4), Err(State));
    spi.write32(12, 1 << 22).unwrap();
    spi.write32(0, 0x201).unwrap();
    spi.write8(0x20, 4).unwrap();
    for offset in [4, 8, 12] {
        assert_eq!(spi.write32(offset, 0), Err(State));
    }
    assert_eq!(spi.write32(0x20, 3), Err(Access));
    assert_eq!(spi.read32(0x30), Err(Access));
    assert_eq!(spi.write32(0x18, 2), Err(Configuration));
    assert_eq!(spi.read32(1), Err(Access));
    spi.advance_kernel_clocks(16);
    assert_eq!(spi.read8(0x30), Ok(4));
}

#[test]
fn the_peer_observes_complete_frames_only_and_disable_discards_partial_frames() {
    let mut seen = Vec::new();
    {
        let mut spi = Spi::new(|byte| {
            seen.push(byte);
            0x73
        });
        spi.write32(8, 0x70027).unwrap();
        spi.write32(12, 1 << 22).unwrap();
        spi.write32(0, 0x201).unwrap();
        spi.write8(0x20, 0x24).unwrap();
        spi.advance_kernel_clocks(16);
        assert_eq!(spi.read32(0x14), Ok(0x3002));
        spi.write8(0x20, 0x25).unwrap();
        spi.advance_kernel_clocks(15);
        spi.write32(0, 0x200).unwrap();
        spi.advance_kernel_clocks(u32::MAX);
        assert_eq!(spi.read32(0), Ok(0));
    }
    assert_eq!(seen, [0x24]);
}

#[test]
fn simplex_tx_only_sends_without_rx_overrun_and_modf_disables_master() {
    let mut seen = Vec::new();
    {
        let mut spi = Spi::new(|b| {
            seen.push(b);
            0xff
        });
        // CFG2: MASTER | COMM=01 (simplex TX) | SSM with SSI=0 faults immediately at SPE=0.
        spi.write32(12, (1 << 26) | (1 << 22) | (1 << 17)).unwrap();
        assert_eq!(spi.read32(12).unwrap() & (1 << 22), 0);
        assert_ne!(spi.read32(0x14).unwrap() & (1 << 9), 0); // MODF
        // SPE cannot be set while MODF remains latched.
        spi.write32(0, 1).unwrap();
        assert_eq!(spi.read32(0), Ok(0));
        spi.write32(0x18, 1 << 9).unwrap();
        assert_eq!(spi.read32(0x14).unwrap() & (1 << 9), 0);

        // Set SSI=1 before restoring MASTER; send 20 bytes without reading RXDR -> no OVR, no RXP.
        spi.write32(0, 0x1000).unwrap();
        spi.write32(12, (1 << 26) | (1 << 22) | (1 << 17)).unwrap();
        spi.write32(0, 0x1201).unwrap(); // SSI | CSTART | SPE
        for b in 0..20u8 {
            spi.write8(0x20, b).unwrap();
            spi.advance_kernel_clocks(16);
        }
        assert_eq!(spi.read32(0x14).unwrap() & (64 | 1), 0); // no OVR, no RXP
        assert_eq!(spi.read8(0x30), Err(State));
    }
    assert_eq!(seen.len(), 20);

    // Hardware-NSS (SSM=0): external NSS pulled low triggers MODF even while SPE=0.
    let mut spi = Spi::new(|b| b);
    spi.write32(12, 1 << 22).unwrap();
    spi.set_nss_low(true);
    assert_eq!(spi.read32(12).unwrap() & (1 << 22), 0);
    assert_ne!(spi.read32(0x14).unwrap() & (1 << 9), 0);

    // Hardware-NSS (SSM=0) while enabled also clears SPE and MASTER.
    let mut spi = Spi::new(|b| b);
    spi.write32(12, 1 << 22).unwrap();
    spi.write32(0, 0x201).unwrap();
    spi.set_nss_low(true);
    assert_eq!(spi.read32(0), Ok(0));
    assert_eq!(spi.read32(12).unwrap() & (1 << 22), 0);
    assert_ne!(spi.read32(0x14).unwrap() & (1 << 9), 0);
}

#[test]
fn software_nss_can_fault_on_either_level_and_ssoe_disables_modf() {
    for active_high in [0, 1] {
        let master = (1 << 26) | (1 << 22) | (active_high << 28);
        let inactive = (1 - active_high) << 12;
        let active = active_high << 12;

        for start_inactive in [false, true] {
            let mut spi = Spi::new(|b| b);
            spi.set_nss_low(active_high == 0); // Software NSS ignores the physical input.
            if start_inactive {
                spi.write32(0, inactive).unwrap();
                spi.write32(0x0c, master).unwrap();
                spi.write32(0, 0x201 | inactive).unwrap();
                assert_eq!(spi.read32(0), Ok(0x201 | inactive));
                assert_eq!(spi.read32(0x14).unwrap() & 0x200, 0);
                spi.write32(0, 0x201 | active).unwrap();
            } else {
                spi.write32(0, active).unwrap();
                spi.write32(0x0c, master).unwrap();
            }
            assert_eq!(spi.read32(0).unwrap() & 0x201, 0);
            assert_eq!(spi.read32(0x0c).unwrap() & (1 << 22), 0);
            assert_eq!(spi.read32(0x14).unwrap() & 0x200, 0x200);
        }

        // SSOE = 1 suppresses MODF even when SSM = 1 and SSI is at the active level.
        let mut spi = Spi::new(|b| b);
        spi.write32(0, active).unwrap();
        spi.write32(0x0c, master | (1 << 29)).unwrap();
        spi.write32(0, 0x201 | active).unwrap();
        assert_eq!(spi.read32(0), Ok(0x201 | active));
        assert_eq!(spi.read32(0x0c), Ok(master | (1 << 29)));
        assert_eq!(spi.read32(0x14).unwrap() & 0x200, 0);
    }
}
