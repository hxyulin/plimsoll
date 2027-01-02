//! Register-level CAN evidence for RM0468 Rev 3 §§61.4.18–22, 61.5 and 61.7.

use plimsoll::stm32h723::{CanBus, CanFrame, CanId, CanLevel, FdcanBank, RegisterError, WireFrame};

const BASES: [u32; 3] = [0x4000_a000, 0x4000_a400, 0x4000_d400];
const B: u32 = BASES[0];
const RAM: u32 = 0x4000_ac00;
const XTD: u32 = 1 << 30;

fn configure(dev: &mut FdcanBank, base: u32, registers: &[(u32, u32)]) {
    dev.write32(base + 0x18, 1).unwrap();
    dev.write32(base + 0x18, 3).unwrap();
    for &(offset, value) in registers {
        dev.write32(base + offset, value).unwrap();
    }
}

fn start(dev: &mut FdcanBank, bus: u8, mode: u32) {
    let base = BASES[usize::from(bus - 1)];
    dev.write32(base + 0x18, mode | 3).unwrap();
    dev.write32(base + 0x18, mode).unwrap();
    dev.observe_bits(bus, CanLevel::Recessive, 11).unwrap();
}

fn classic(id: CanId, byte: u8) -> WireFrame {
    WireFrame {
        id,
        data: vec![byte],
        fdf: false,
        brs: false,
    }
}

#[test]
fn extended_can_fd_preserves_all_64_payload_bytes_across_message_ram() {
    let mut dev = FdcanBank::default();
    configure(&mut dev, B, &[(0xc0, 0x0100_0000), (0xc8, 7)]);
    configure(&mut dev, BASES[1], &[(0xa0, 0x0001_0100), (0xbc, 7)]);
    start(&mut dev, 1, 0x300);
    start(&mut dev, 2, 0x300);
    let frame = WireFrame {
        id: CanId::Extended(0x1abc_def0),
        data: (0..64).collect(),
        fdf: true,
        brs: true,
    };
    dev.write64(RAM, 0x003f_0000_5abc_def0).unwrap();
    for (i, payload) in frame.data.as_chunks::<8>().0.iter().enumerate() {
        dev.write64(RAM + 8 * (i as u32 + 1), u64::from_le_bytes(*payload))
            .unwrap();
    }
    dev.write32(B + 0xd0, 1).unwrap();
    assert_eq!(dev.arbitrate(1, None), Err(RegisterError::Configuration));
    assert_eq!(dev.read32(B + 0xcc), Ok(1));
    assert_eq!(dev.arbitrate_wire(1, None), Ok(Some(frame.clone())));
    assert_eq!(dev.read32(B + 0xd8), Ok(1));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0x700, 0);
    assert_eq!(dev.arbitrate_wire(2, Some(frame)), Ok(None));
    assert_eq!(dev.read64(RAM + 0x100), Ok(0x803f_0000_5abc_def0));
    for i in 1..=8 {
        assert_eq!(dev.read64(RAM + 0x100 + 8 * i), dev.read64(RAM + 8 * i));
    }
    assert_eq!(dev.read32(BASES[1] + 0x44).unwrap() & 0x3700, 0x3000);
    assert_eq!(dev.read32(BASES[1] + 0x44).unwrap() & 0x3700, 0x0700);
}

#[test]
fn standard_wins_against_an_extended_id_with_the_same_base() {
    let mut dev = FdcanBank::default();
    configure(&mut dev, B, &[(0xc0, 1 << 16), (0xa0, 0x0001_0100)]);
    start(&mut dev, 1, 0);
    let standard = CanFrame {
        id: 0x321,
        data: vec![0x34],
        fd: false,
        brs: false,
    };
    let standard_wire = WireFrame::from(standard.clone());
    let extended_id = 0x321 << 18;
    let extended = classic(CanId::Extended(extended_id), 0x12);
    assert_eq!(CanFrame::try_from(standard_wire.clone()), Ok(standard));
    assert_eq!(
        CanFrame::try_from(extended.clone()),
        Err(RegisterError::Configuration)
    );
    assert!(CanId::Extended(extended_id - 1) < standard_wire.id);
    assert!(standard_wire.id < extended.id);
    assert!(extended.id < CanId::Extended(extended_id + 1));

    dev.write32(RAM, XTD | extended_id).unwrap();
    dev.write32(B + 0xd0, 1).unwrap();
    assert_eq!(dev.arbitrate_wire(1, Some(standard_wire)), Ok(None));
    assert_eq!(dev.read32(B + 0xcc), Ok(1));
    assert_eq!(dev.read32(RAM + 0x100), Ok(0x321 << 18));
    assert_eq!(
        dev.arbitrate_wire(1, None).unwrap().unwrap().id,
        extended.id
    );
}

#[test]
fn extended_filters_apply_xidam_and_preserve_received_identifiers() {
    let mut dev = FdcanBank::default();
    assert_eq!(dev.read32(B + 0x90), Ok(0x1fff_ffff));
    assert_eq!(dev.read32(B + 0x8c), Err(RegisterError::Access));
    configure(
        &mut dev,
        B,
        &[
            (0x80, 8),
            (0x88, 0x0006_0200),
            (0x90, 0x1eff_ffff),
            (0xa0, 0x0004_0400),
            (0xb0, 0x0002_0600),
        ],
    );
    let filters = [
        (0x0000_0020, 1, 0x0000_0025, 0), // Masked range to FIFO 0.
        (0x0000_0030, 2, 0x0000_0031, 1), // Masked dual ID to FIFO 1.
        (0x0000_0040, 5, 0x0000_00f0, 2), // Classic mask to priority FIFO 0.
        (0x0100_0060, 1, 0x0100_0065, 3), // Unmasked range to FIFO 0.
        (0x0000_0077, 3, 0x0000_0077, 1), // Reject.
        (0x0000_0080, 4, 0x0000_0080, 1), // Priority only.
    ];
    for (i, (first, action, second, kind)) in filters.into_iter().enumerate() {
        dev.write32(RAM + 0x200 + 8 * i as u32, action << 29 | first)
            .unwrap();
        dev.write32(RAM + 0x204 + 8 * i as u32, kind << 30 | second)
            .unwrap();
    }
    start(&mut dev, 1, 0);
    for id in [0x0100_0022, 0x0100_0031, 0x0100_004a] {
        assert_eq!(
            dev.arbitrate_wire(1, Some(classic(CanId::Extended(id), 0x42))),
            Ok(None)
        );
    }
    assert_eq!(dev.read32(B + 0x94), Ok(0x8281));
    assert_eq!(dev.read32(B + 0x50).unwrap() & (1 << 8), 1 << 8);
    dev.write32(B + 0x50, 1 << 8).unwrap();
    for id in [0x0100_0065, 0x65, 0x77, 0x80] {
        assert_eq!(
            dev.arbitrate_wire(1, Some(classic(CanId::Extended(id), 0x42))),
            Ok(None)
        );
    }
    assert_eq!(dev.read32(B + 0x94), Ok(0x8500));
    assert_eq!(dev.read32(B + 0x50).unwrap() & (1 << 8), 1 << 8);
    assert_eq!(dev.read32(B + 0xa4).unwrap() & 127, 3);
    assert_eq!(dev.read32(B + 0xb4).unwrap() & 127, 1);
    assert_eq!(dev.read64(RAM + 0x400), Ok(0x0001_0000_4100_0022));
    assert_eq!(dev.read64(RAM + 0x600), Ok(0x0101_0000_4100_0031));
    assert_eq!(dev.read64(RAM + 0x410), Ok(0x0201_0000_4100_004a));
    assert_eq!(dev.read64(RAM + 0x420), Ok(0x0301_0000_4100_0065));
}

#[test]
fn the_global_filter_routes_unmatched_extended_data_and_can_reject_remote_frames() {
    for anfe in 0..4 {
        let mut dev = FdcanBank::default();
        configure(
            &mut dev,
            B,
            &[
                (0x80, 0x20 | anfe << 2 | 1),
                (0xa0, 0x0002_0100),
                (0xb0, 0x0002_0200),
            ],
        );
        start(&mut dev, 1, 0);
        let id = CanId::Extended(0x123_4567);
        assert_eq!(dev.receive_remote(1, id, 8), Ok(()));
        assert_eq!(dev.arbitrate_wire(1, Some(classic(id, 1))), Ok(None));
        for (fifo, status) in [0xa4, 0xb4].into_iter().enumerate() {
            assert_eq!(
                dev.read32(B + status).unwrap() & 127,
                u32::from(anfe == fifo as u32)
            );
        }
        if anfe < 2 {
            assert_eq!(
                dev.read64(RAM + 0x100 * (anfe + 1)),
                Ok(0x8001_0000_4123_4567)
            );
        }
    }
    let mut dev = FdcanBank::default();
    configure(&mut dev, B, &[(0xa0, 0x0001_0100)]);
    start(&mut dev, 1, 0);
    assert_eq!(
        dev.receive_remote(1, CanId::Extended(0x123_4567), 8),
        Ok(())
    );
    assert_eq!(dev.read64(RAM + 0x100), Ok(0x8008_0000_6123_4567));
}

#[test]
fn dedicated_transmit_buffers_compete_with_the_fifo_head_or_with_the_entire_queue() {
    for queue in [false, true] {
        let mut dev = FdcanBank::default();
        configure(&mut dev, B, &[(0xc0, 0x0202_0000 | u32::from(queue) << 30)]);
        start(&mut dev, 1, 0);
        for (slot, word) in [0x80 << 18, XTD | 0x100 << 18, 0x100 << 18, 0x20 << 18]
            .into_iter()
            .enumerate()
        {
            dev.write32(RAM + 16 * slot as u32, word).unwrap();
        }
        let empty = if queue { 0x0002_0000 } else { 0x0002_0202 };
        assert_eq!(dev.read32(B + 0xc4), Ok(empty));
        if !queue {
            assert_eq!(dev.write32(B + 0xd0, 0b1001), Err(RegisterError::State));
            assert_eq!(dev.read32(B + 0xcc), Ok(0));
        }
        dev.write32(B + 0xd0, 0b1111).unwrap();
        let order = if queue { [3, 0, 2, 1] } else { [0, 2, 3, 1] };
        let ids = [
            CanId::Standard(0x80),
            CanId::Extended(0x100 << 18),
            CanId::Standard(0x100),
            CanId::Standard(0x20),
        ];
        let mut pending = 0b1111;
        for slot in order {
            assert_eq!(dev.arbitrate_wire(1, None).unwrap().unwrap().id, ids[slot]);
            pending &= !(1 << slot);
            assert_eq!(dev.read32(B + 0xcc), Ok(pending));
            assert_eq!(dev.read32(B + 0xd8), Ok(15 ^ pending));
            if !queue && slot == 0 {
                assert_eq!(dev.read32(B + 0xc4), Ok(0x0022_0200));
                assert_eq!(dev.read32(B + 0x50).unwrap() & (1 << 11), 0);
            }
        }
        assert_eq!(
            dev.read32(B + 0x50).unwrap() & (1 << 11),
            u32::from(!queue) << 11
        );
    }

    let mut dev = FdcanBank::default();
    configure(&mut dev, B, &[(0xc0, 32 << 16)]);
    assert_eq!(
        dev.write32(B + 0xc0, 1 << 24 | 32 << 16),
        Err(RegisterError::Configuration)
    );
    start(&mut dev, 1, 0);
    dev.write32(B + 0xd0, 1 << 31).unwrap();
    assert!(dev.arbitrate_wire(1, None).unwrap().is_some());
    assert_eq!(dev.read32(B + 0xd8), Ok(1 << 31));
}

#[test]
fn dedicated_receive_buffers_latch_independent_new_data_flags_until_cleared() {
    let mut dev = FdcanBank::default();
    configure(
        &mut dev,
        B,
        &[
            (0x80, 0x28),
            (0x84, 0x0002_0100),
            (0x88, 0x0001_0200),
            (0xa0, 0x0001_0300),
            (0xac, 0x0400),
            (0xbc, 1 << 8),
        ],
    );
    let extended = 0x123_4567;
    dev.write32(RAM + 0x100, 3 << 30 | 7 << 27 | 0x120 << 16 | 2)
        .unwrap();
    dev.write32(RAM + 0x104, 1 << 30 | 1 << 27 | 0x120 << 16 | 0x120)
        .unwrap();
    dev.write32(RAM + 0x200, 7 << 29 | extended).unwrap();
    dev.write32(RAM + 0x204, 3 << 30 | 63).unwrap();
    start(&mut dev, 1, 0);
    dev.write32(B + 0x54, 1 << 19).unwrap();
    dev.write32(B + 0x5c, 1).unwrap();

    for frame in [
        classic(CanId::Standard(0x120), 2),
        classic(CanId::Extended(extended), 63),
    ] {
        dev.arbitrate_wire(1, Some(frame)).unwrap();
    }
    assert_eq!(dev.read64(RAM + 0x428), Ok(0x0001_0000_0480_0000));
    assert_eq!(dev.read64(RAM + 0x8ec), Err(RegisterError::Access));
    assert_eq!(dev.read32(RAM + 0x8ec), Ok(XTD | extended));
    assert_eq!(dev.read32(RAM + 0x8f4), Ok(63));
    assert_eq!(dev.read32(B + 0x98), Ok(1 << 2));
    assert_eq!(dev.read32(B + 0x9c), Ok(1 << 31));
    assert_eq!(dev.pending_irqs().collect::<Vec<_>>(), [19]);
    dev.write32(B + 0x50, 1 << 19).unwrap();
    assert_eq!(dev.pending_irqs().next(), None);
    dev.arbitrate_wire(1, Some(classic(CanId::Standard(0x120), 0xcc)))
        .unwrap();
    assert_eq!(dev.read32(RAM + 0x430), Ok(2));
    assert_eq!(dev.read32(RAM + 0x308), Ok(0xcc));
    dev.write32(B + 0x9c, 1 << 30).unwrap();
    assert_eq!(dev.read32(B + 0x9c), Ok(1 << 31));
    dev.write32(B + 0x9c, 1 << 31).unwrap();
    assert_eq!(dev.read32(B + 0x9c), Ok(0));
    assert_eq!(dev.read32(B + 0x98), Ok(1 << 2));
    dev.write32(B + 0x98, 1 << 2).unwrap();
    dev.arbitrate_wire(1, Some(classic(CanId::Standard(0x120), 0xaa)))
        .unwrap();
    assert_eq!(dev.read32(RAM + 0x430), Ok(0xaa));
    assert_eq!(dev.read32(B + 0x98), Ok(1 << 2));
    assert_eq!(dev.pending_irqs().collect::<Vec<_>>(), [19]);
}

#[test]
fn tdc_is_protected_and_doublewords_are_aligned_ram_only() {
    let mut dev = FdcanBank::default();
    assert_eq!(
        dev.write32(B + 0x0c, 0x0080_0a33),
        Err(RegisterError::State)
    );
    configure(&mut dev, B, &[(0x0c, 0x0080_0a33)]);
    assert_eq!(dev.read32(B + 0x0c), Ok(0x0080_0a33));
    assert_eq!(
        dev.write32(B + 0x0c, 0x0080_0a34),
        Err(RegisterError::Configuration)
    );
    start(&mut dev, 1, 0);
    assert_eq!(dev.write32(B + 0x0c, 0xa33), Err(RegisterError::State));
    assert_eq!(dev.read32(B + 0x0c), Ok(0x0080_0a33));
    dev.write64(0x4000_d3f8, 0x0123_4567_89ab_cdef).unwrap();
    assert_eq!(dev.read32(0x4000_d3f8), Ok(0x89ab_cdef));
    assert_eq!(dev.read32(0x4000_d3fc), Ok(0x0123_4567));
    for invalid in [RAM - 8, RAM + 4, 0x4000_d3fc, 0x4000_d400, u32::MAX] {
        assert_eq!(dev.write64(invalid, 0), Err(RegisterError::Access));
        assert_eq!(dev.read64(invalid), Err(RegisterError::Access));
    }
    assert_eq!(dev.read64(0x4000_d3f8), Ok(0x0123_4567_89ab_cdef));
}

#[test]
fn repeated_missing_ack_reaches_passive_while_bit_errors_drive_bus_off() {
    let mut dev = FdcanBank::default();
    configure(&mut dev, B, &[(0xc0, 1 << 16)]);
    start(&mut dev, 1, 0);
    dev.write32(B + 0xd0, 1).unwrap();

    for _ in 0..12 {
        dev.tx_ack_error(1).unwrap();
    }
    assert_eq!(dev.read32(B + 0x40), Ok(12 << 16 | 96));
    assert_eq!(dev.read32(B + 0x40), Ok(96));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0xff, 0x4b);
    assert_eq!(dev.read32(B + 0x44).unwrap() & 7, 7);
    assert_eq!(dev.read32(B + 0x50).unwrap() & 0x0380_0000, 1 << 24);
    dev.write32(B + 0x50, u32::MAX).unwrap();

    for _ in 0..64 {
        dev.tx_ack_error(1).unwrap();
    }
    assert_eq!(dev.read32(B + 0x40), Ok(4 << 16 | 128));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0xff, 0x6b);
    assert_eq!(dev.read32(B + 0x50).unwrap() & 0x0380_0000, 1 << 23);
    assert_eq!(dev.read32(B + 0xcc), Ok(1));
    assert_eq!(dev.read32(B + 0xd8), Ok(0));
    assert!(dev.arbitrate_wire(1, None).unwrap().is_some());
    assert_eq!(dev.read32(B + 0x40), Ok(127));
    dev.write32(B + 0xd0, 1).unwrap();
    dev.tx_ack_error(1).unwrap();
    assert_eq!(dev.read32(B + 0x40), Ok(1 << 16 | 128));
    dev.write32(B + 0x50, u32::MAX).unwrap();

    for _ in 0..15 {
        dev.tx_bit_error(1).unwrap();
    }
    assert_eq!(dev.read32(B + 0x40), Ok(15 << 16 | 248));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0xff, 0x6d);
    dev.tx_bit_error(1).unwrap();
    assert_eq!(dev.bus_off(1), Ok(true));
    assert_eq!(dev.active(1), Ok(false));
    assert_eq!(dev.read32(B + 0x40), Ok(1 << 16 | 255));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0xff, 0xe5);
    assert_eq!(dev.read32(B + 0x50).unwrap() & 0x0380_0000, 1 << 25);
    assert_eq!(dev.read32(B + 0x18), Ok(1));
    assert_eq!(dev.read32(B + 0xcc), Ok(1));
    assert_eq!(dev.tx_ack_error(1), Err(RegisterError::State));

    dev.write32(B + 0x18, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 23).unwrap();
    dev.observe_bits(1, CanLevel::Dominant, 1).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 10).unwrap();
    assert_eq!(dev.read32(B + 0x40).unwrap() & 0x7f00, 2 << 8);
    dev.observe_bits(1, CanLevel::Recessive, 127 * 11 - 9)
        .unwrap();
    assert_eq!(dev.read32(B + 0x40).unwrap() & 0xffff, 0);
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0xe0, 0);
    assert!(dev.arbitrate_wire(1, None).unwrap().is_some());
}

#[test]
fn receive_errors_raise_warning_and_passive_and_valid_reception_decrements_rec() {
    let mut dev = FdcanBank::default();
    configure(&mut dev, B, &[(0x80, 0x28)]);
    assert_eq!(dev.rx_error(1, false), Err(RegisterError::State));
    start(&mut dev, 1, 0);
    let frame = classic(CanId::Standard(0), 0);
    dev.rx_error(1, false).unwrap();
    assert_eq!(dev.read32(B + 0x40), Ok(0x0001_0100));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 7, 1);
    dev.arbitrate_wire(1, Some(frame.clone())).unwrap();
    assert_eq!(dev.read32(B + 0x40), Ok(0));
    for _ in 0..16 {
        dev.rx_error(1, true).unwrap();
    }
    assert_eq!(dev.read32(B + 0x40), Ok(0x0010_ff00));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0xff, 0x6d);
    assert_eq!(dev.read32(B + 0x50).unwrap() & 0x0380_0000, 3 << 23);
    dev.write32(B + 0x50, u32::MAX).unwrap();
    dev.arbitrate_wire(1, Some(frame.clone())).unwrap();
    assert_eq!(dev.read32(B + 0x40), Ok(0x0000_7f00));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0xff, 0x48);
    assert_eq!(dev.read32(B + 0x50).unwrap() & 0x0380_0000, 1 << 23);

    for _ in 0..241 {
        dev.rx_error(1, false).unwrap();
        dev.arbitrate_wire(1, Some(frame.clone())).unwrap();
    }
    for _ in 0..15 {
        dev.rx_error(1, false).unwrap();
    }
    assert_eq!(dev.read32(B + 0x50).unwrap() & (1 << 22), 1 << 22);
    assert_eq!(dev.read32(B + 0x40), Ok(0x00ff_ff00));
    assert_eq!(dev.read32(B + 0x40), Ok(0x0000_ff00));
    assert_eq!(dev.read32(B + 0x44).unwrap() & 0x80, 0);
}

fn node(bus: u8, id_word: u32) -> FdcanBank {
    let mut dev = FdcanBank::default();
    let base = BASES[usize::from(bus - 1)];
    configure(&mut dev, base, &[(0xc0, 1 << 16), (0xa0, 0x0004_0100)]);
    start(&mut dev, bus, 0);
    dev.write32(RAM, id_word).unwrap();
    dev.write32(base + 0xd0, 1).unwrap();
    dev
}

#[test]
fn three_controllers_exchange_the_winner_and_a_disconnected_controller_retries() {
    let mut a = node(1, 0x300 << 18);
    let mut b = node(2, XTD | 0x200 << 18);
    let mut c = node(3, 0x500 << 18);
    b.tx_ack_error(2).unwrap();
    c.rx_error(3, true).unwrap();
    let three = CanBus::arbitrate(&mut [(&mut a, 1), (&mut b, 2), (&mut c, 3)], None).unwrap();
    let (winner, frame) = three.unwrap();
    assert_eq!(winner, Some(1));
    assert_eq!(frame.id, CanId::Extended(0x200 << 18));
    assert_eq!(b.read32(BASES[1] + 0x40).unwrap() & 255, 7);
    assert_eq!(a.read32(B + 0xcc), Ok(1));
    assert_eq!(b.read32(BASES[1] + 0xcc), Ok(0));
    assert_eq!(c.read32(BASES[2] + 0xcc), Ok(1));
    assert_eq!(a.read32(RAM + 0x100), Ok(XTD | 0x200 << 18));
    assert_eq!(c.read32(RAM + 0x100), Ok(XTD | 0x200 << 18));
    assert_eq!(c.read32(BASES[2] + 0x40).unwrap() & 0x7f00, 7 << 8);

    for _ in 0..32 {
        c.tx_bit_error(3).unwrap();
    }
    configure(&mut b, BASES[1], &[]);
    start(&mut b, 2, 1 << 5);
    b.write32(BASES[1] + 0xd0, 1).unwrap();
    assert_eq!(
        CanBus::arbitrate(&mut [(&mut a, 1), (&mut b, 2), (&mut c, 3)], None),
        Ok(None)
    );
    assert_eq!(a.read32(B + 0x40), Ok(0x0001_0008));
    assert_eq!(a.read32(B + 0xcc), Ok(1));
    let external = classic(CanId::Standard(0x700), 0);
    let result = CanBus::arbitrate(&mut [(&mut a, 1), (&mut b, 2), (&mut c, 3)], Some(external));
    assert_eq!(result.unwrap().unwrap().0, Some(0));
    assert_eq!(a.read32(B + 0x40), Ok(7));
    // Verified on STM32H723VG Rev Z: pure MON = 1 ignores TXBAR, keeping TXBRP == 0.
    assert_eq!(b.read32(BASES[1] + 0xcc), Ok(0));
    assert_eq!(c.read32(BASES[2] + 0xcc), Ok(1));
    assert_eq!(b.read32(BASES[1] + 0xa4).unwrap() & 127, 0);
    assert_eq!(c.read32(BASES[2] + 0xa4).unwrap() & 127, 1);

    let external = classic(CanId::Standard(0x12), 0x34);
    assert_eq!(
        CanBus::arbitrate(
            &mut [(&mut a, 1), (&mut b, 2), (&mut c, 3)],
            Some(external.clone())
        ),
        Ok(Some((None, external)))
    );
    assert_eq!(a.read32(RAM + 0x110), Ok(0x12 << 18));
}

#[test]
fn collisions_and_bad_receive_layouts_leave_pending_transmissions_armed() {
    let mut a = node(1, 0x200 << 18);
    let mut b = node(1, 0x100 << 18);
    let mut c = node(1, 0x200 << 18);
    assert_eq!(
        CanBus::arbitrate(&mut [(&mut a, 1), (&mut b, 1), (&mut c, 1)], None),
        Err(RegisterError::State)
    );
    for dev in [&mut a, &mut b, &mut c] {
        assert_eq!(dev.read32(B + 0xcc), Ok(1));
        assert_eq!(dev.read32(B + 0xd8), Ok(0));
        assert_eq!(dev.read32(B + 0xa4).unwrap() & 127, 0);
    }

    configure(&mut c, B, &[(0xa0, 0x0001_27fc)]);
    start(&mut c, 1, 0);
    assert_eq!(
        CanBus::arbitrate(&mut [(&mut a, 1), (&mut b, 1), (&mut c, 1)], None),
        Err(RegisterError::Configuration)
    );
    assert_eq!(b.read32(B + 0xcc), Ok(1));
    assert_eq!(a.read32(B + 0xa4).unwrap() & 127, 0);
    assert_eq!(c.read32(B + 0xa4).unwrap() & 127, 0);
}

#[test]
fn internal_loopback_delivers_extended_and_fd_frames_without_external_peers() {
    let mut dev = FdcanBank::default();
    // Enter INIT + CCE first, then enable FDOE + BRSE + TEST + MON and TEST.LBCK.
    dev.write32(B + 0x18, 3).unwrap();
    dev.write32(B + 0x18, 0x3a3).unwrap();
    dev.write32(B + 0x10, 0x10).unwrap();
    dev.write32(B + 0x80, 0).unwrap(); // GFC: accept non-matching std/ext into FIFO0
    dev.write32(B + 0xa0, 0x0002_0100).unwrap(); // RXF0C: 2 elements at 0x100
    dev.write32(B + 0xbc, 0x0000_0007).unwrap(); // RXESC: 64-byte FIFO0
    dev.write32(B + 0xc0, 0x0100_0200).unwrap(); // TXBC: 1 FIFO element at 0x200
    dev.write32(B + 0xc8, 0x0000_0007).unwrap(); // TXESC: 64-byte TX buffer
    dev.write32(B + 0x18, 0x3a0).unwrap(); // leave INIT with FDOE|BRSE|TEST|MON

    // Extended 29-bit FD+BRS frame (12 bytes, DLC=9).
    dev.write32(RAM + 0x200, (1 << 30) | 0x1abc_def5).unwrap();
    dev.write32(RAM + 0x204, (1 << 21) | (1 << 20) | (9 << 16))
        .unwrap();
    dev.write32(RAM + 0x208, 0x1122_3344).unwrap();
    dev.write32(RAM + 0x20c, 0x5566_7788).unwrap();
    dev.write32(RAM + 0x210, 0x99aa_bbcc).unwrap();
    dev.write32(B + 0xd0, 1).unwrap();

    assert_eq!(dev.pump_loopback(1), Ok(true));
    assert_eq!(dev.read32(B + 0xd8), Ok(1));
    assert_eq!(dev.read32(B + 0xa4).unwrap() & 127, 1);
    assert_eq!(dev.read32(RAM + 0x100), Ok((1 << 30) | 0x1abc_def5));
    assert_eq!(dev.read32(RAM + 0x108), Ok(0x1122_3344));
    assert_eq!(dev.read32(RAM + 0x10c), Ok(0x5566_7788));
    assert_eq!(dev.read32(RAM + 0x110), Ok(0x99aa_bbcc));
}
