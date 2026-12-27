//! RM0468 Rev 3 Tables 7, 140, 503 and §§61.4.1–3, 18–19, 21, 61.5.12–18, 26–42.
use plimsoll::stm32h723::{CanFrame, CanLevel::Recessive, Exception, Fdcan1, Interrupts};

fn classic(id: u16) -> CanFrame {
    CanFrame {
        id,
        data: vec![1, 2, 3, 4],
        fd: false,
        brs: false,
    }
}

fn configured() -> Fdcan1 {
    let mut d = Fdcan1::default();
    d.write32(0x4000_a018, 3).unwrap();
    d.write32(0x4000_a0a0, 0x0102_0100).unwrap();
    d.write32(0x4000_a0b0, 0x0202_0200).unwrap();
    d.write32(0x4000_a0c0, 0x0200_0300).unwrap();
    d.write32(0x4000_a018, 0).unwrap();
    d.observe_bits(Recessive, 11);
    d
}

fn queue(d: &mut Fdcan1) {
    for (addr, id) in [(0x4000_af00, 0x300), (0x4000_af10, 0x100)] {
        d.write32(addr, id << 18).unwrap();
        d.write32(addr + 4, 4 << 16).unwrap();
        d.write32(addr + 8, 0x0403_0201).unwrap();
    }
    d.write32(0x4000_a0d0, 3).unwrap();
}

#[test]
fn only_the_head_arbitrates_and_a_loss_preserves_both_requests() {
    let mut d = configured();
    queue(&mut d);
    d.write32(0x4000_a0e0, 1).unwrap();
    assert_eq!(d.arbitrate(Some(&classic(0x200))).unwrap(), None);
    assert_eq!(d.read32(0x4000_a0cc).unwrap(), 3);
    assert_eq!(d.read32(0x4000_a040).unwrap(), 0);
    assert_eq!(d.read32(0x4000_ad00).unwrap(), 0x200 << 18);
    assert_eq!(d.arbitrate(None).unwrap(), Some(classic(0x300)));
    assert_eq!(d.read32(0x4000_a050).unwrap(), 0x203);
    d.write32(0x4000_a050, 0x200).unwrap();
    assert_eq!(
        d.arbitrate(Some(&classic(0x200))).unwrap(),
        Some(classic(0x100))
    );
    assert_eq!(d.read32(0x4000_a050).unwrap(), 0x803);
    assert_eq!(d.read32(0x4000_a0d8).unwrap(), 3);
    assert_eq!(d.read32(0x4000_a0c4).unwrap(), 2);
}

#[test]
fn both_blocking_fifos_preserve_the_oldest_frames_and_acknowledge_through_wrap() {
    let mut d = configured();
    d.write32(0x4000_a018, 1).unwrap();
    d.write32(0x4000_a018, 3).unwrap();
    d.write32(0x4000_a084, 0x0001_0000).unwrap();
    d.write32(0x4000_ac00, 0x1100_01ff).unwrap();
    d.write32(0x4000_a018, 0).unwrap();
    d.observe_bits(Recessive, 11);
    for (id, ram, status, shift) in [
        (1, 0x4000_ad00, 0x4000_a0a4, 0),
        (0x100, 0x4000_ae00, 0x4000_a0b4, 4),
    ] {
        for i in 0..3 {
            d.arbitrate(Some(&classic(id + i))).unwrap();
        }
        assert_eq!(d.read32(status).unwrap(), 0x0300_0002);
        assert_eq!(d.read32(ram).unwrap(), u32::from(id) << 18);
        assert_eq!(
            d.read32(ram + 4).unwrap(),
            if shift == 0 { 0x8004_0000 } else { 0x40000 }
        );
        assert_eq!(d.read32(ram + 8).unwrap(), 0x0403_0201);
        assert_eq!(d.read32(0x4000_a050).unwrap() >> shift & 15, 15);
        d.write32(0x4000_a050, 8 << shift).unwrap();
        assert_eq!(d.read32(status).unwrap(), 0x0100_0002);
        d.write32(status + 4, 0).unwrap();
        d.arbitrate(Some(&classic(id + 3))).unwrap();
        d.write32(status + 4, 0).unwrap();
        assert_eq!(d.read32(status).unwrap(), 0x10100);
        assert!(d.write32(status + 4, 1).is_err());
    }
}

#[test]
fn bus_off_retains_the_head_and_reading_the_error_log_consumes_only_the_log() {
    let mut d = configured();
    queue(&mut d);
    for i in 1..=32 {
        d.tx_bit_error().unwrap();
        let state = match i {
            1..=11 => 0,
            12..=15 => 64,
            16..=31 => 96,
            _ => 224,
        };
        assert_eq!(d.read32(0x4000_a044).unwrap() & 0xe7, state | 5);
    }
    assert_eq!(d.read32(0x4000_a040).unwrap() >> 16, 32);
    assert_eq!(d.read32(0x4000_a040).unwrap() >> 16, 0);
    assert_eq!(d.read32(0x4000_a050).unwrap(), 0x0b80_0000);
    d.write32(0x4000_a050, 0x0b80_0000).unwrap();
    d.observe_bits(Recessive, 1420);
    assert_eq!(d.read32(0x4000_a018).unwrap(), 1);
    d.write32(0x4000_a018, 0).unwrap();
    d.observe_bits(Recessive, 110);
    assert_eq!(d.read32(0x4000_a040).unwrap() >> 8, 10);
    d.observe_bits(Recessive, 1309);
    // The extra hold bit gates only the transmitter.
    let mut receiver = d.clone();
    receiver.arbitrate(Some(&classic(42))).unwrap();
    assert_eq!(receiver.read32(0x4000_a0a4).unwrap() & 127, 1);
    assert_eq!(d.arbitrate(None).unwrap(), None);
    assert_eq!(d.read32(0x4000_a040).unwrap(), 0);
    assert_eq!(d.read32(0x4000_a050).unwrap(), 0x0b80_0000);
    d.observe_bits(Recessive, 1);
    assert_eq!(d.arbitrate(None).unwrap(), Some(classic(0x300)));
    assert_eq!(d.arbitrate(None).unwrap(), Some(classic(0x100)));
    assert_eq!(d.arbitrate(None).unwrap(), None);
}

#[test]
fn a_switched_fd_frame_uses_the_programmed_element_stride_and_dlc() {
    let mut d = configured();
    d.write32(0x4000_a018, 1).unwrap();
    d.write32(0x4000_a018, 3).unwrap();
    d.write32(0x4000_a0bc, 7).unwrap();
    d.write32(0x4000_a0c8, 7).unwrap();
    d.write32(0x4000_a018, 0x300).unwrap();
    d.observe_bits(Recessive, 11);
    let frame = CanFrame {
        id: 42,
        data: (0..64).collect(),
        fd: true,
        brs: true,
    };
    for _ in 0..2 {
        d.arbitrate(Some(&frame)).unwrap();
    }
    assert_eq!(d.read32(0x4000_ad4c).unwrap(), 0x803f_0000);
    assert_eq!(d.read32(0x4000_ad8c).unwrap(), 0x3f3e_3d3c);
    assert_eq!(d.read32(0x4000_a044).unwrap(), 0x300f);
    assert_eq!(d.read32(0x4000_a044).unwrap(), 0x70f);
    for i in (0..72).step_by(4) {
        let value = d.read32(0x4000_ad48 + i).unwrap();
        d.write32(0x4000_af00 + i, value).unwrap();
    }
    d.write32(0x4000_a0d0, 1).unwrap();
    assert_eq!(d.arbitrate(None).unwrap(), Some(frame));
}

#[test]
fn masked_flags_reach_the_selected_nvic_line_when_enabled() {
    for (line, irq) in [(0, 19), (1, 21)] {
        let mut io = Interrupts::default();
        for (addr, v) in [
            (0xe000_e100, 0x280000u32),
            (0x4000_a018, 3),
            (0x4000_a0a0, 0x10000),
            (0x4000_a018, 0),
            (0x4000_a058, line),
            (0x4000_a05c, 1 << line),
        ] {
            io.write(addr, &v.to_le_bytes()).unwrap();
        }
        io.fdcan1_bits(Recessive, 11).unwrap();
        io.fdcan1_arbitrate(Some(&classic(7))).unwrap();
        assert_eq!(io.select(false), None);
        io.write(0x4000_a054, &1u32.to_le_bytes()).unwrap();
        assert_eq!(io.select(false).unwrap().0, Exception::External(irq));
    }
}

#[test]
fn rejected_accesses_and_gaps_are_atomic_and_cce_purges_the_fifo() {
    let mut d = configured();
    d.write32(0x4000_d3fc, 42).unwrap();
    assert_eq!(d.read32(0x4000_d3fc).unwrap(), 42);
    let saved = d.clone();
    for (addr, v) in [
        (0x4000_a0d0, 2),
        (0x4000_a0c0, 0),
        (0x4000_d400, 1),
        (0x4000_d3fd, 0),
    ] {
        assert!(d.write32(addr, v).is_err());
        assert_eq!(d, saved);
    }
    queue(&mut d);
    d.write32(0x4000_a018, 1).unwrap();
    assert_eq!(d.read32(0x4000_a0cc).unwrap(), 3);
    d.write32(0x4000_a018, 3).unwrap();
    assert_eq!(d.read32(0x4000_a0cc).unwrap(), 0);
    assert_eq!(d.read32(0x4000_a0c0).unwrap(), 0x0200_0300);
}

#[test]
fn successful_retries_clear_passive_and_warning_and_the_log_saturates_across_recoveries() {
    let mut d = configured();
    queue(&mut d);
    for _ in 0..16 {
        d.tx_bit_error().unwrap();
    }
    d.write32(0x4000_a050, 0x0980_0000).unwrap();
    for i in 0..33 {
        assert!(d.arbitrate(None).unwrap().is_some());
        assert_eq!(d.read32(0x4000_a040).unwrap() & 255, 127 - i);
        let state = if i < 32 { 0x40 } else { 0 };
        assert_eq!(d.read32(0x4000_a044).unwrap() & 0x67, state);
        if i == 0 {
            assert_eq!(d.read32(0x4000_a050).unwrap(), 1 << 23);
        }
        d.write32(0x4000_a0d0, 1 << (i % 2)).unwrap();
    }
    assert_eq!(d.read32(0x4000_a050).unwrap(), 3 << 23);

    let mut d = configured();
    queue(&mut d);
    for i in 1..=256 {
        d.tx_bit_error().unwrap();
        if i == 255 {
            assert_eq!(d.read32(0x4000_a050).unwrap() & (1 << 22), 0);
        }
        if i % 32 == 0 {
            d.write32(0x4000_a018, 0).unwrap();
            d.observe_bits(Recessive, 1420);
        }
    }
    assert_ne!(d.read32(0x4000_a050).unwrap() & (1 << 22), 0);
    assert_eq!(d.read32(0x4000_a040).unwrap(), 255 << 16);
    assert_eq!(d.read32(0x4000_a040).unwrap(), 0);
}

#[test]
fn missing_ack_stops_at_error_passive_without_bus_off_and_rec_recovers_on_rx() {
    let mut d = configured();
    queue(&mut d);
    for _ in 0..40 {
        d.tx_ack_error().unwrap();
    }
    // ISO 11898-1 §12.1.4.2: ACK errors stall at Error-Passive (TEC = 128), never Bus-Off.
    assert_eq!(d.read32(0x4000_a040).unwrap() & 255, 128);
    let psr = d.read32(0x4000_a044).unwrap();
    assert_eq!(psr & 0xe7, 0x60 | 3); // EW | EP, BO clear, LEC = 3 (ACK error)
    assert_eq!(d.read32(0x4000_a0cc).unwrap(), 3); // TXBRP preserved

    // RX errors advance REC up to Error-Passive (RP = 1) without Bus-Off, then recover on RX.
    for _ in 0..130 {
        d.rx_error(1).unwrap();
    }
    let ecr = d.read32(0x4000_a040).unwrap();
    assert_eq!((ecr >> 8) & 0xff, 0xff); // REC=127, RP=1
    assert_eq!(d.arbitrate(Some(&classic(0x10))).unwrap(), None);
    let ecr_after_rx = d.read32(0x4000_a040).unwrap();
    assert_eq!((ecr_after_rx >> 8) & 0xff, 127); // RP cleared, REC=127
    assert_eq!(d.arbitrate(Some(&classic(0x10))).unwrap(), None);
    assert_eq!((d.read32(0x4000_a040).unwrap() >> 8) & 0xff, 126);
}

#[test]
fn dbtp_rejects_dsjw_above_dtseg2_and_flags_brs_timestamp_conflict() {
    let mut d = Fdcan1::default();
    d.write32(0x4000_a018, 3).unwrap();
    // DSJW=4 > DTSEG2=2 must be rejected atomically.
    assert!(d.write32(0x4000_a00c, (2 << 4) | 4).is_err());
    assert_eq!(d.read32(0x4000_a00c).unwrap(), 0xa33);
    // Valid DBTP: DSJW=2 <= DTSEG2=2.
    d.write32(0x4000_a00c, (2 << 4) | 2).unwrap();
    // Internal timestamps (TSCC=1) conflict with BRSE=1 (RM0468 §61.5.8).
    d.write32(0x4000_a020, 1).unwrap();
    assert!(d.timestamp_valid_for_brs());
    d.write32(0x4000_a018, 0x303).unwrap();
    assert!(!d.timestamp_valid_for_brs());
}
