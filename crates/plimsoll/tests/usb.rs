//! RM0468 Rev 3 §§62.14, 62.15.6. ES0491 Rev 9 §2.23.1 concerns host mode only.
use plimsoll::stm32h723::{
    RegisterError::{Access, Configuration, State},
    UsbOtgHs,
};

fn connected() -> UsbOtgHs {
    let mut usb = UsbOtgHs::default();
    usb.write32(0, 0xc0).unwrap();
    usb.write32(0x0c, 0x4000_1440).unwrap();
    usb.write32(0x38, 0x10000).unwrap();
    usb.write32(0x800, 0x0220_0003).unwrap();
    usb.write32(0x804, 0).unwrap();
    usb.bus_reset().unwrap();
    usb.write32(0x14, 0x3000).unwrap();
    usb
}

#[test]
fn reset_values_include_both_ends_of_each_endpoint_bank() {
    let mut usb = UsbOtgHs::default();
    for (offset, value) in [
        (0, 0x10000),
        (4, 0),
        (8, 0),
        (12, 0x1400),
        (16, 0x8000_0000),
        (20, 0x0400_0020),
        (24, 0),
        (28, 0),
        (32, 0),
        (36, 1024),
        (40, 0x0200_0200),
        (0x3c, 0x2300),
        (0x104, 0x0200_0400),
        (0x120, 0x0200_1200),
        (0x800, 0x0220_0000),
        (0x804, 2),
        (0x808, 0x10),
        (0x810, 0),
        (0x814, 0),
        (0x818, 0),
        (0x81c, 0),
        (0x834, 0),
        (0x900, 0),
        (0x908, 128),
        (0x910, 0),
        (0x918, 512),
        (0xa00, 0),
        (0xa08, 128),
        (0xa10, 0),
        (0xa18, 512),
        (0xb00, 0x8000),
        (0xb08, 128),
        (0xb10, 0),
        (0xc00, 0),
        (0xc08, 128),
        (0xc10, 0),
        (0xe00, 0x200b_8000),
    ] {
        assert_eq!(usb.read32(offset), Ok(value), "offset {offset:#x}");
    }
    assert_eq!(usb.read32(0x38).unwrap() >> 16, 0);
    assert!(usb.soft_disconnected());
    assert_eq!(usb.bus_reset(), Err(State));
}

#[test]
fn bus_reset_drops_old_packets_and_soft_reset_preserves_only_selected_fields() {
    let mut usb = connected();
    usb.write32(0x800, 0x0220_07f3).unwrap();
    assert_eq!(usb.device_address(), 127);
    usb.write32(0x1000, 1).unwrap();
    usb.write32(8, 1).unwrap();
    usb.write32(0x18, 0x1000).unwrap();
    usb.bus_reset().unwrap();
    assert_eq!(usb.device_address(), 0);
    assert_eq!(usb.read32(0x918), Ok(512));
    assert!(usb.irq_asserted());
    usb.write32(0x14, 0x1000).unwrap();
    assert!(!usb.irq_asserted());
    assert_eq!(usb.read32(0x14), Ok(0x0400_2020));
    usb.write32(0x10, 1).unwrap();
    assert_eq!(usb.read32(0x800), Ok(0x0220_0003));
    assert_eq!(usb.read32(0x38), Ok(0x10000));
    assert_eq!(usb.read32(8), Ok(0));
    assert_eq!(usb.read32(12), Ok(0x1400));
    assert!(!usb.soft_disconnected());
}

#[test]
fn setup_completion_interrupt_waits_for_the_status_pop_and_every_mask() {
    let mut usb = connected();
    usb.write32(8, 1).unwrap();
    usb.write32(0x18, 1 << 19).unwrap();
    usb.write32(0x814, 8).unwrap();
    usb.write32(0xb10, 3 << 29).unwrap();
    usb.deliver_setup([0x80, 6, 0, 1, 0, 0, 18, 0]).unwrap();
    assert_eq!(usb.read32(0xb10), Ok(2 << 29));
    usb.write32(0x14, 0x0400_0030).unwrap();
    assert_eq!(usb.read32(0x14), Ok(0x0400_0030));
    for reg in [0x1c, 0x1c, 0x20] {
        assert_eq!(usb.read32(reg), Ok(0xc0080));
    }
    assert_eq!(usb.read32(0x20), Err(State));
    assert_eq!(usb.read32(0x1000), Ok(0x0100_0680));
    assert_eq!(usb.read32(0x1000), Ok(18 << 16));
    assert_eq!(usb.read32(0x818), Ok(0));
    assert_eq!(usb.read32(0x20), Ok(0x80000));
    assert_eq!(usb.read32(0x818), Ok(1 << 16));
    assert!(!usb.irq_asserted());
    usb.write32(0x81c, 1 << 16).unwrap();
    assert!(usb.irq_asserted());
    usb.write32(0xb08, 8).unwrap();
    assert!(!usb.irq_asserted());
    assert_eq!(usb.read32(0x14), Ok(0x0400_0020));
}

#[test]
fn global_out_nak_gates_out_delivery_and_tears_down_active_out_endpoint() {
    let mut usb = connected();
    usb.write32(0xb30, (1 << 19) | 64).unwrap();
    usb.write32(
        0xb20,
        (1 << 31) | (1 << 28) | (1 << 26) | (2 << 18) | (1 << 15) | 64,
    )
    .unwrap();
    // SGONAK (bit 9) asserts GINTSTS.GOUTNAKEFF (bit 7) and blocks OUT packets.
    usb.write32(0x804, 1 << 9).unwrap();
    assert_eq!(usb.read32(0x804), Ok(0));
    assert_eq!(usb.read32(0x14).unwrap() & (1 << 7), 1 << 7);
    assert_eq!(usb.deliver_out(1, &[1, 2]), Err(State));
    // RM0468 §62.15.6 OUT disable while global OUT NAK is effective.
    usb.write32(0xb20, (1 << 30) | (1 << 27) | (2 << 18) | (1 << 15) | 64)
        .unwrap();
    assert_eq!(usb.read32(0xb20).unwrap() & (1 << 31), 0);
    assert_eq!(usb.read32(0xb28).unwrap() & 2, 2);
    usb.write32(0xb28, 2).unwrap();
    // CGONAK (bit 10) releases GOUTNAKEFF and SD0PID resets DATA0 toggle.
    usb.write32(0x804, 1 << 10).unwrap();
    assert_eq!(usb.read32(0x14).unwrap() & (1 << 7), 0);
    usb.write32(0xb30, (1 << 19) | 64).unwrap();
    usb.write32(
        0xb20,
        (1 << 31) | (1 << 28) | (1 << 26) | (2 << 18) | (1 << 15) | 64,
    )
    .unwrap();
    assert_eq!(usb.read32(0xb20).unwrap() & (1 << 16), 0);
    usb.deliver_out(1, &[0x80, 1]).unwrap();
    assert_eq!(usb.read32(0xb20).unwrap() & (1 << 16), 1 << 16);
}

#[test]
fn short_out_packets_need_fifo_space_and_rearming_and_toggle_the_pid() {
    let mut usb = connected();
    usb.write32(0xb30, 0x80040).unwrap();
    usb.write32(0xb20, 0x8408_8040).unwrap();
    usb.write32(0x24, 3).unwrap();
    let data = [1, 2, 3, 4, 5];
    let before = usb.clone();
    assert_eq!(usb.deliver_out(1, &data), Err(State));
    assert_eq!(usb, before);
    usb.write32(0x24, 4).unwrap();
    usb.deliver_out(1, &data).unwrap();
    assert_eq!(usb.read32(0x20), Ok(0x40051));
    assert_eq!(usb.read32(0x1000), Ok(0x0403_0201));
    assert_eq!(usb.read32(0x1000), Ok(5));
    assert_eq!(usb.read32(0x20), Ok(0x60001));
    assert_eq!(usb.read32(0xb30), Ok(59));
    assert_eq!(usb.read32(0xb28), Ok(0x81));
    usb.write32(0xb30, 0x80040).unwrap();
    assert_eq!(usb.deliver_out(1, &data), Err(State));
    usb.write32(0xb20, 0x8408_8040).unwrap();
    usb.deliver_out(1, &data).unwrap();
    assert_eq!(usb.read32(0x1c), Ok(0x50051));
    usb.write32(0x10, 0x10).unwrap();
    assert_eq!(usb.read32(0x1c), Ok(0));
}

#[test]
fn only_a_host_ack_completes_in_and_txfe_tracks_fifo_words() {
    let mut usb = connected();
    usb.write32(8, 128).unwrap();
    usb.write32(0x120, 0x0010_0080).unwrap();
    usb.write32(0x810, 1).unwrap();
    usb.write32(0x81c, 256).unwrap();
    usb.write32(0x18, 1 << 18).unwrap();
    usb.write32(0xa10, 0x80005).unwrap();
    usb.write32(0xa00, 0x860c_8040).unwrap();
    usb.write32(0x9000, 0x0403_0201).unwrap();
    assert_eq!(usb.read32(0xa18), Ok(15));
    assert_eq!(usb.take_in(8), None);
    usb.write32(0x9000, 0xffff_ff05).unwrap();
    assert_eq!(usb.read32(0xa08), Ok(0));
    assert_eq!(usb.take_in(8), Some(vec![1, 2, 3, 4, 5]));
    assert_eq!(usb.take_in(8), None);
    assert_eq!(usb.read32(0xa18), Ok(16));
    assert_eq!(usb.read32(0x818), Ok(256));
    assert!(!usb.irq_asserted());
    usb.write32(8, 129).unwrap();
    assert!(usb.irq_asserted());
    usb.write32(0xa08, 0x81).unwrap();
    assert_eq!(usb.read32(0xa08), Ok(0x80));
    assert!(!usb.irq_asserted());
    usb.write32(0x834, 256).unwrap();
    assert!(usb.irq_asserted());
    usb.write32(0x9000, 1).unwrap();
    assert!(!usb.irq_asserted());
    usb.write32(0x10, 0x220).unwrap();
    assert!(usb.irq_asserted());
}

#[test]
fn ep_zero_supports_zero_length_packets_and_disconnect_blocks_host_tokens() {
    let mut usb = connected();
    usb.write32(0x910, 0x80000).unwrap();
    usb.write32(0x900, 0x8400_0000).unwrap();
    assert_eq!(usb.take_in(0), Some(vec![]));
    usb.write32(0xb00, 0x0400_0000).unwrap();
    usb.deliver_out(0, &[]).unwrap();
    assert_eq!(usb.read32(0x20), Ok(0x50000));
    assert_eq!(usb.read32(0x20), Ok(0x60000));
    usb.write32(0x804, 2).unwrap();
    assert!(usb.soft_disconnected());
    assert_eq!(usb.deliver_setup([0; 8]), Err(State));
}

#[test]
fn invalid_registers_modes_and_host_packets_have_no_side_effects() {
    let mut usb = connected();
    let before = usb.clone();
    for (reg, value, error) in [
        (8, 0x20, Configuration),
        (12, 1 << 29, Configuration),
        (0x24, 1025, Configuration),
        (0x104, 0x000f_0000, Configuration),
        (0x124, 0, Access),
        (0x10, 0x260, Configuration),
        (0x18, 1, Configuration),
        (0x800, 0x0220_0000, Configuration),
        (0x814, 128, Configuration),
        (0x818, 1, Access),
        (0x930, 1 << 29, Configuration),
        (0x920, 0x8648_8040, Configuration),
        (0x938, 0, Access),
        (0xc20, 1, Access),
        (0x1004, 0, Access),
        (0xa000, 0, Access),
    ] {
        assert_eq!(usb.write32(reg, value), Err(error), "offset {reg:#x}");
        assert_eq!(usb, before);
    }
    assert_eq!(usb.deliver_out(9, &[]), Err(Access));
    assert_eq!(usb.deliver_out(1, &[0; 65]), Err(Configuration));
    assert_eq!(usb.take_in(9), None);
    assert_eq!(usb, before);
}

#[test]
fn half_empty_and_empty_tx_thresholds_are_read_only_levels() {
    let mut usb = connected();
    usb.write32(0x104, 0x0010_0040).unwrap();
    usb.write32(0x834, 2).unwrap();
    for word in 0..8 {
        usb.write32(0x2000, word).unwrap();
    }
    assert_eq!(usb.read32(0x928), Ok(128));
    usb.write32(0x928, 128).unwrap();
    assert_eq!(usb.read32(0x818), Ok(2));
    usb.write32(0x2000, 8).unwrap();
    assert_eq!(usb.read32(0x818), Ok(0));
    for word in 9..16 {
        usb.write32(0x2000, word).unwrap();
    }
    assert_eq!(usb.write32(0x2000, 16), Err(State));
    usb.write32(0x10, 0x60).unwrap();
    usb.write32(8, 128).unwrap();
    assert_eq!(usb.read32(0x818), Ok(2));
    usb.write32(0x2000, 0).unwrap();
    assert_eq!(usb.read32(0x818), Ok(0));
}

#[test]
fn frame_numbers_wrap_and_three_milliseconds_of_silence_suspend_the_device() {
    let mut usb = connected();
    usb.advance_us(2_047_999);
    assert_eq!(usb.read32(0x808).unwrap() >> 8, 2047);
    usb.advance_us(1);
    assert_eq!(usb.read32(0x808).unwrap() >> 8, 0);
    usb.set_sof(false).unwrap();
    usb.advance_us(2999);
    assert_eq!(usb.read32(0x808).unwrap() & 1, 0);
    usb.advance_us(1);
    assert_eq!(usb.read32(0x808).unwrap() & 1, 1);
    assert_ne!(usb.read32(0x14).unwrap() & 0x800, 0);
    usb.set_sof(true).unwrap();
    assert_eq!(usb.read32(0x808).unwrap() & 1, 0);
    assert_ne!(usb.read32(0x14).unwrap() >> 31, 0);
}

#[test]
fn ep_zero_out_tracks_the_in_packet_size() {
    let mut usb = connected();
    usb.write32(0x900, 3).unwrap();
    usb.write32(0xb00, 0x0400_0000).unwrap();
    assert_eq!(usb.read32(0xb00), Ok(0x8003));
    usb.write32(0xb10, 0x80009).unwrap();
    let before = usb.clone();
    assert_eq!(usb.write32(0xb00, 0x8400_0000), Err(Configuration));
    assert_eq!(usb, before);
}

#[test]
fn flushing_an_active_in_tx_fifo_fails_until_snak_and_epdis_complete() {
    for manual in [false, true] {
        let mut usb = connected();
        usb.set_manual_epdis(manual);
        // Configure Bulk IN EP1 (MPS=64, TXFIFO=1) and queue one packet with EPENA=1.
        usb.write32(0x104, 0x0020_0040).unwrap();
        usb.write32(0x920, (1 << 22) | (2 << 18) | (1 << 15) | 64)
            .unwrap();
        usb.write32(0x930, (1 << 19) | 4).unwrap();
        usb.write32(
            0x920,
            (1 << 31) | (1 << 26) | (1 << 22) | (2 << 18) | (1 << 15) | 64,
        )
        .unwrap();
        usb.write32(0x2000, 0xdead_beef).unwrap();

        // RM0468 §62.14.5. Flushing TXFIFO 1 or all FIFOs with EPENA=1 fails atomically.
        let before = usb.clone();
        assert_eq!(usb.write32(0x10, (1 << 6) | 0x20), Err(State));
        assert_eq!(usb.write32(0x10, (16 << 6) | 0x20), Err(State));
        assert_eq!(usb, before);

        // Proper teardown sequence: SNAK -> INEPNE latched -> EPDIS -> TXFFLSH succeeds.
        let ctl = usb.read32(0x920).unwrap();
        usb.write32(0x920, ctl | (1 << 27)).unwrap();
        assert_ne!(usb.read32(0x928).unwrap() & (1 << 6), 0); // INEPNE
        usb.write32(0x920, ctl | (1 << 30) | (1 << 27)).unwrap();
        if manual {
            let pending = usb.clone();
            assert_ne!(usb.read32(0x920).unwrap() & (1 << 31), 0);
            assert_eq!(usb.read32(0x928).unwrap() & 2, 0);
            assert_eq!(usb.write32(0x10, (1 << 6) | 0x20), Err(State));
            assert_eq!(usb.complete_epdis(2), Err(State));
            assert_eq!(usb.complete_epdis(9), Err(Access));
            assert_eq!(usb, pending);
            usb.complete_epdis(1).unwrap();
        }
        assert_eq!(usb.complete_epdis(1), Err(State));
        assert_eq!(usb.read32(0x920).unwrap() & (1 << 31), 0); // EPENA cleared
        assert_ne!(usb.read32(0x928).unwrap() & 2, 0); // EPDISD
        usb.write32(0x10, (1 << 6) | 0x20).unwrap();
        assert_eq!(usb.read32(0x938), Ok(0x20)); // TXFIFO 1 fully drained
    }
}

#[test]
fn bulk_endpoints_transfer_multiple_packets_and_short_out_ends_transfer_early() {
    let mut usb = connected();
    // Bulk IN EP1: 130 bytes across 3 packets (64 + 64 + 2).
    usb.write32(0x104, 0x0040_0040).unwrap();
    usb.write32(0x920, (1 << 22) | (2 << 18) | (1 << 15) | 64)
        .unwrap();
    usb.write32(0x930, (3 << 19) | 130).unwrap();
    usb.write32(
        0x920,
        (1 << 31) | (1 << 26) | (1 << 22) | (2 << 18) | (1 << 15) | 64,
    )
    .unwrap();
    for word in 0..33u32 {
        usb.write32(0x2000, word).unwrap();
    }
    let p1 = usb.take_in(1).unwrap();
    assert_eq!(p1.len(), 64);
    assert_eq!(usb.read32(0x928).unwrap() & 1, 0); // XFRC not yet set
    assert_ne!(usb.read32(0x920).unwrap() & (1 << 31), 0); // EPENA still set
    let p2 = usb.take_in(1).unwrap();
    assert_eq!(p2.len(), 64);
    assert_eq!(usb.read32(0x928).unwrap() & 1, 0);
    let p3 = usb.take_in(1).unwrap();
    assert_eq!(p3.len(), 2);
    assert_eq!(usb.read32(0x928).unwrap() & 1, 1); // XFRC set on last packet
    assert_eq!(usb.read32(0x920).unwrap() & (1 << 31), 0);

    // Bulk OUT EP1: armed for 3 packets (192 bytes); 64 + 10 short packet terminates early.
    usb.write32(0xb20, (2 << 18) | (1 << 15) | 64).unwrap();
    usb.write32(0xb30, (3 << 19) | 192).unwrap();
    usb.write32(0xb20, (1 << 31) | (1 << 26) | (2 << 18) | (1 << 15) | 64)
        .unwrap();
    usb.deliver_out(1, &[0xaa; 64]).unwrap();
    assert_ne!(usb.read32(0xb20).unwrap() & (1 << 31), 0); // still enabled after full packet
    assert_eq!(usb.read32(0xb20).unwrap() & (1 << 17), 0); // NAK still clear
    usb.deliver_out(1, &[0xbb; 10]).unwrap();
    assert_ne!(usb.read32(0xb20).unwrap() & (1 << 17), 0); // NAK set after short packet
    // Pop packet 1 (status + 16 words), packet 2 (status + 3 words), then completion status.
    let s1 = usb.read32(0x20).unwrap();
    assert_eq!((s1 >> 17) & 15, 2);
    assert_eq!((s1 >> 4) & 0x7ff, 64);
    for _ in 0..16 {
        assert_eq!(usb.read32(0x1000), Ok(0xaaaa_aaaa));
    }
    let s2 = usb.read32(0x20).unwrap();
    assert_eq!((s2 >> 17) & 15, 2);
    assert_eq!((s2 >> 4) & 0x7ff, 10);
    for _ in 0..3 {
        usb.read32(0x1000).unwrap();
    }
    let done = usb.read32(0x20).unwrap();
    assert_eq!((done >> 17) & 15, 3);
    assert_eq!(usb.read32(0xb28).unwrap() & 1, 1);
    assert_eq!(usb.read32(0xb20).unwrap() & (1 << 31), 0);
}

#[test]
fn the_core_reports_dedicated_in_fifos_and_eight_non_control_in_endpoints() {
    let mut usb = UsbOtgHs::default();
    assert_eq!(usb.read32(0x50).map(|v| (v >> 25) & 31), Ok(0x11));
    assert_eq!(usb.write32(0x50, 0), Err(Access));
    assert_eq!(usb.read32(0x50), Ok(0xe3f0_0030));
}
