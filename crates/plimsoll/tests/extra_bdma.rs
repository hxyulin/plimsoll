//! RM0468 Rev 3 Tables 6, 7, 115, 121 and 140, §§16.4.5–7, 16.6 and 17.6.2.
//! Serialized beats exclude ES0491 Rev 9 §§2.4.1 and 2.6 races.

use plimsoll::stm32h723::{RegisterError, extra::Bdma};

#[test]
fn all_eight_channels_have_independent_addresses_flags_and_irqs() {
    let mut dma = Bdma::default();
    let mut ram = [0; 0x4000];
    assert_eq!(Bdma::IRQ_BASE, 129);
    assert_eq!(dma.read32(0x5802_5400), Ok(0));
    for i in 0..8 {
        let base = 0x5802_5408 + 20 * i;
        for reg in [base, base + 4, base + 8, base + 12, 0x5802_5800 + i * 4] {
            assert_eq!(dma.read32(reg), Ok(0));
        }
        dma.write32(base + 4, 2).unwrap();
        dma.write32(base + 8, 0x3800_0000).unwrap();
        dma.write32(base + 12, 0x3800_0010 + 2 * i).unwrap();
        dma.write32(base, 0x40c7).unwrap();
        ram[..2].copy_from_slice(&[i as u8, 0xfe]);
        assert_eq!(dma.memory_to_memory(i as u8, &mut ram), Ok(true));
        assert_eq!(dma.read32(base + 4), Ok(1));
        assert_eq!(dma.read32(0x5802_5400), Ok(5 << (4 * i)));
        assert_eq!(dma.pending_irqs(), 1 << i);
        dma.write32(0x5802_5404, 4 << (4 * i)).unwrap();
        assert_eq!(dma.pending_irqs(), 0);
        assert_eq!(dma.memory_to_memory(i as u8, &mut ram), Ok(true));
        assert_eq!(dma.read32(0x5802_5400), Ok(3 << (4 * i)));
        assert_eq!(dma.read32(base + 4), Ok(0));
        assert_eq!(dma.read32(base + 8), Ok(0x3800_0000));
        assert_eq!(dma.read32(base), Ok(0x40c7));
        dma.write32(0x5802_5404, 1 << (4 * i)).unwrap();
        assert_eq!(dma.read32(0x5802_5400), Ok(0));
    }
    assert_eq!(
        &ram[16..32],
        &[
            0, 254, 1, 254, 2, 254, 3, 254, 4, 254, 5, 254, 6, 254, 7, 254
        ]
    );
}

#[test]
fn the_last_aligned_word_succeeds_and_the_next_beat_disables_the_channel() {
    let mut dma = Bdma::default();
    let mut ram = [0; 0x4000];
    ram[..4].copy_from_slice(&[1, 2, 3, 4]);
    dma.write32(0x5802_5498, 2).unwrap();
    dma.write32(0x5802_549c, 0x3800_3fff).unwrap();
    dma.write32(0x5802_54a0, 0x3800_0001).unwrap();
    dma.write32(0x5802_5494, 0x4a59).unwrap();
    assert_eq!(dma.memory_to_memory(7, &mut ram), Ok(true));
    assert_eq!(&ram[0x3ffc..], &[1, 2, 3, 4]);
    let before = ram;
    assert_eq!(dma.memory_to_memory(7, &mut ram), Ok(false));
    assert_eq!(ram, before);
    assert_eq!(dma.read32(0x5802_5494), Ok(0x4a58));
    assert_eq!(dma.read32(0x5802_5498), Ok(1));
    assert_eq!(dma.read32(0x5802_5400), Ok(0xd000_0000));
    assert_eq!(dma.pending_irqs(), 0x80);
    assert_eq!(dma.write32(0x5802_5494, 0x4a59), Err(RegisterError::State));
    dma.write32(0x5802_5404, 0x8000_0000).unwrap();
    assert_eq!(dma.read32(0x5802_5400), Ok(0x5000_0000));
    assert_eq!(dma.pending_irqs(), 0);
}

#[test]
fn inaccessible_memory_faults_without_consuming_a_count_or_writing_sram4() {
    for address in [
        0x2000_0000,
        0x2400_0000,
        0x3000_0000,
        0x3800_4000,
        0x3800_ffff,
        u32::MAX,
    ] {
        let mut dma = Bdma::default();
        let mut ram = [0; 0x4000];
        dma.write32(0x5802_5800, 17).unwrap();
        dma.write32(0x5802_540c, 1).unwrap();
        dma.write32(0x5802_5410, 0x5802_6040).unwrap();
        dma.write32(0x5802_5414, address).unwrap();
        dma.write32(0x5802_5408, 0x509).unwrap();
        assert_eq!(dma.receive(17, 0xabc, &mut ram), Ok(false));
        assert_eq!(dma.read32(0x5802_5400), Ok(9));
        assert_eq!(dma.read32(0x5802_540c), Ok(1));
        assert_eq!(dma.pending_irqs(), 1);
        assert_eq!(ram, [0; 0x4000]);
    }
}

#[test]
fn circular_adc3_requests_zero_extend_halfwords_and_reload_the_address() {
    let mut dma = Bdma::default();
    let mut ram = [0xff; 0x4000];
    dma.write32(0x5802_581c, 17).unwrap();
    dma.write32(0x5802_5498, 2).unwrap();
    dma.write32(0x5802_549c, 0x5802_6040).unwrap();
    dma.write32(0x5802_54a0, 0x3800_0000).unwrap();
    dma.write32(0x5802_5494, 0x9a7).unwrap();
    for raw in [0x123, 0x456] {
        assert_eq!(dma.receive(17, raw, &mut ram), Ok(true));
    }
    assert_eq!(dma.read32(0x5802_5498), Ok(2));
    assert_eq!(dma.read32(0x5802_5400), Ok(0x7000_0000));
    assert_eq!(dma.receive(17, 0x9876_0abc, &mut ram), Ok(true));
    assert_eq!(&ram[..8], &[0xbc, 10, 0, 0, 0x56, 4, 0, 0]);
}

#[test]
fn lpuart1_spi6_and_i2c4_route_rx_and_tx_to_different_registers() {
    for (rx, tx, rdr, tdr) in [
        (9, 10, 0x5800_0c24, 0x5800_0c28),
        (11, 12, 0x5800_1430, 0x5800_1420),
        (13, 14, 0x5800_1c24, 0x5800_1c28),
    ] {
        let mut dma = Bdma::default();
        let mut ram = [0; 0x4000];
        for (i, route, address, cr) in [(0, rx, rdr, 1), (1, tx, tdr, 0x11)] {
            let base = 0x5802_5408 + 20 * i;
            dma.write32(0x5802_5800 + 4 * i, u32::from(route)).unwrap();
            dma.write32(base + 4, 1).unwrap();
            dma.write32(base + 8, address).unwrap();
            dma.write32(base + 12, 0x3800_3fff).unwrap();
            dma.write32(base, cr).unwrap();
        }
        assert_eq!(dma.receive(rx, 0x1234, &mut ram), Ok(true));
        assert_eq!(dma.transmit(tx, &ram), Ok(Some(0x34)));
        assert_eq!(dma.transmit(tx, &ram), Err(RegisterError::State));
    }
}

#[test]
fn unsupported_modes_and_bad_routes_are_rejected_before_a_transfer() {
    let mut dma = Bdma::default();
    let mut ram = [0; 0x4000];
    let before = dma;
    for value in [0x4021, 0x300, 0xc00, 0x8000] {
        assert_eq!(
            dma.write32(0x5802_5408, value),
            Err(RegisterError::Configuration)
        );
    }
    assert_eq!(
        dma.write32(0x5802_5800, 18),
        Err(RegisterError::Configuration)
    );
    assert_eq!(
        dma.write32(0x5802_540c, 65536),
        Err(RegisterError::Configuration)
    );
    assert_eq!(dma.write32(0x5802_540a, 1), Err(RegisterError::Access));
    assert_eq!(dma, before);
    dma.write32(0x5802_5800, 9).unwrap();
    dma.write32(0x5802_540c, 4).unwrap();
    dma.write32(0x5802_5410, 0x5800_0c28).unwrap();
    dma.write32(0x5802_5408, 1).unwrap();
    let before = dma;
    assert_eq!(
        dma.receive(9, 1, &mut ram),
        Err(RegisterError::Configuration)
    );
    assert_eq!(
        dma.write32(0x5802_5414, 0x3800_0000),
        Err(RegisterError::State)
    );
    assert_eq!(dma, before);
}

#[test]
fn a_faulting_source_preserves_the_destination_and_an_active_channel_protects_configuration() {
    let mut dma = Bdma::default();
    let mut ram = [0xaa; 0x4000];
    dma.write32(0x5802_540c, 2).unwrap();
    dma.write32(0x5802_5410, 0x2400_0000).unwrap();
    dma.write32(0x5802_5414, 0x3800_0000).unwrap();
    dma.write32(0x5802_5408, 0x4009).unwrap();
    let before = dma;
    assert_eq!(dma.write32(0x5802_5408, 0x400b), Err(RegisterError::State));
    assert_eq!(dma, before);
    assert_eq!(dma.memory_to_memory(0, &mut ram), Ok(false));
    assert_eq!(dma.read32(0x5802_5400), Ok(9));
    assert_eq!(dma.read32(0x5802_540c), Ok(2));
    assert_eq!(ram, [0xaa; 0x4000]);
}
