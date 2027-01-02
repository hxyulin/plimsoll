//! ISO 11898-1:2015 §§10.9.7–8 and 12.1.4.2 and RM0468 Rev 3 §§61.5.12–13.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{
    CanBus, CanId, CanLevel, FdcanBank, FdcanCluster, RegisterError, WireFrame,
};

fn identifier() -> CanId {
    if kani::any() {
        CanId::Standard(kani::any::<u16>() & 0x7ff)
    } else {
        CanId::Extended(kani::any::<u32>() & 0x1fff_ffff)
    }
}

fn arbitration_bits(id: CanId) -> u32 {
    match id {
        // Pad after the dominant RTR and IDE bits in a standard data frame.
        CanId::Standard(id) => u32::from(id) << 20,
        // SRR and IDE are recessive in extended data frames.
        CanId::Extended(id) => (id >> 18) << 20 | 3 << 18 | (id & 0x3ffff),
    }
}

#[kani::proof]
fn identifier_order_agrees_with_the_wire_and_is_strict_and_total() {
    let a = identifier();
    let b = identifier();
    let c = identifier();
    assert_eq!(a.cmp(&b), arbitration_bits(a).cmp(&arbitration_bits(b)));
    assert_eq!(a.partial_cmp(&b), Some(a.cmp(&b)));
    assert!(a == b || a < b || b < a);
    assert_eq!(a.cmp(&b).is_eq(), a == b);
    assert!(!(a < b && b < a));
    assert!(a >= b || b >= c || a < c);
    let extended = kani::any::<u32>() & 0x1fff_ffff;
    assert!(CanId::Standard((extended >> 18) as u16) < CanId::Extended(extended));
}

#[kani::proof]
#[kani::unwind(18)]
fn missing_ack_preserves_the_passive_ceiling_and_retries_from_any_tec_up_to_128() {
    let initial = u32::from(kani::any::<u8>());
    kani::assume(initial <= 128);
    let mut dev = FdcanBank::default();
    dev.write32(0x4000_a018, 3).unwrap();
    dev.write32(0x4000_a0c0, 1 << 16).unwrap();
    dev.write32(0x4000_a018, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 11).unwrap();
    dev.write32(0x4000_a0d0, 1).unwrap();

    let failures = initial.div_ceil(8);
    for _ in 0..failures {
        dev.tx_ack_error(1).unwrap();
    }
    for _ in initial..failures * 8 {
        assert!(dev.arbitrate_wire(1, None).unwrap().is_some());
        dev.write32(0x4000_a0d0, 1).unwrap();
    }
    assert_eq!(dev.read32(0x4000_a040).unwrap() & 255, initial);

    dev.tx_ack_error(1).unwrap();
    let tec = dev.read32(0x4000_a040).unwrap() & 255;
    assert_eq!(tec, (initial + 8).min(128));
    assert!(tec <= 128);
    let status = dev.read32(0x4000_a044).unwrap();
    assert_eq!(status & 0xa7, if tec == 128 { 0x23 } else { 3 });
    assert_eq!(dev.read32(0x4000_a018).unwrap() & 1, 0);
    assert_eq!(dev.read32(0x4000_a0cc).unwrap(), 1);
}

const B1: u32 = 0x4000_a000;
const RAM: u32 = 0x4000_ac00;
const XTD: u32 = 1 << 30;

fn ram_id_word(id: CanId) -> u32 {
    match id {
        CanId::Standard(v) => u32::from(v) << 18,
        CanId::Extended(v) => XTD | v,
    }
}

fn armed_node(id: CanId) -> FdcanCluster<32> {
    let mut dev = FdcanCluster::<32>::default();
    dev.write32(B1 + 0x18, 3).unwrap();
    dev.write32(B1 + 0xc0, 1 << 16).unwrap();
    dev.write32(B1 + 0xa0, (1 << 16) | 0x10).unwrap();
    dev.write32(B1 + 0x18, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 11).unwrap();
    dev.write32(RAM, ram_id_word(id)).unwrap();
    dev.write32(RAM + 4, 0).unwrap();
    dev.write32(B1 + 0xd0, 1).unwrap();
    dev
}

#[kani::proof]
#[kani::unwind(6)]
fn extended_id_filters_and_gfc_anfe_route_every_filter_type_and_mask() {
    let id = kani::any::<u32>() & 0x1fff_ffff;
    let xidam = kani::any::<u32>() & 0x1fff_ffff;
    let efid1 = kani::any::<u32>() & 0x1fff_ffff;
    let efid2 = kani::any::<u32>() & 0x1fff_ffff;
    let eft = u32::from(kani::any::<u8>() & 3);
    let efec = u32::from(kani::any::<u8>() & 3);
    let anfe = u32::from(kani::any::<u8>() & 3);

    let mut dev = FdcanCluster::<80>::default();
    dev.write32(B1 + 0x18, 3).unwrap();
    dev.write32(B1 + 0x80, anfe << 2).unwrap();
    dev.write32(B1 + 0x88, (1 << 16) | 0x10).unwrap();
    dev.write32(B1 + 0x90, xidam).unwrap();
    dev.write32(B1 + 0xa0, (1 << 16) | 0x20).unwrap();
    dev.write32(B1 + 0xb0, (1 << 16) | 0x30).unwrap();
    dev.write32(RAM + 0x10, (efec << 29) | efid1).unwrap();
    dev.write32(RAM + 0x14, (eft << 30) | efid2).unwrap();
    dev.write32(B1 + 0x18, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 11).unwrap();

    let frame = WireFrame {
        id: CanId::Extended(id),
        data: Vec::new(),
        fdf: false,
        brs: false,
    };
    assert_eq!(dev.receive_wire(1, &frame), Ok(true));

    let masked = id & xidam;
    let matched = match eft {
        0 => (efid1..=efid2).contains(&masked),
        1 => masked == efid1 || masked == efid2,
        2 => (efid1 ^ masked) & efid2 == 0,
        _ => (efid1..=efid2).contains(&id),
    };
    let expected: Option<(u32, bool)> = if efec != 0 && matched {
        match efec {
            1 => Some((0, false)),
            2 => Some((1, false)),
            _ => None,
        }
    } else if anfe < 2 {
        Some((anfe, true))
    } else {
        None
    };

    assert_eq!(
        dev.read32(B1 + 0xa4).unwrap() & 127,
        u32::from(matches!(expected, Some((0, _))))
    );
    assert_eq!(
        dev.read32(B1 + 0xb4).unwrap() & 127,
        u32::from(matches!(expected, Some((1, _))))
    );
    if let Some((fifo, nonmatching)) = expected {
        let addr = RAM + if fifo == 0 { 0x20 } else { 0x30 };
        assert_eq!(dev.read32(addr), Ok(XTD | id));
        assert_eq!(dev.read32(addr + 4).unwrap() >> 31 != 0, nonmatching);
    }
}

#[kani::proof]
#[kani::unwind(36)]
fn tx_bit_error_enters_bus_off_at_tec_256_and_sets_init() {
    let decrement = u32::from(kani::any::<u8>() & 15);
    let mut dev = FdcanBank::default();
    dev.write32(B1 + 0x18, 3).unwrap();
    dev.write32(B1 + 0xc0, 1 << 16).unwrap();
    dev.write32(B1 + 0x18, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 11).unwrap();
    dev.write32(B1 + 0xd0, 1).unwrap();

    // Reach TEC = 255 (31*8 = 248, -1 = 247, +8 = 255), then step back to 240..=255.
    for _ in 0..31 {
        dev.tx_bit_error(1).unwrap();
    }
    assert!(dev.arbitrate_wire(1, None).unwrap().is_some());
    dev.write32(B1 + 0xd0, 1).unwrap();
    dev.tx_bit_error(1).unwrap();
    for _ in 0..decrement {
        assert!(dev.arbitrate_wire(1, None).unwrap().is_some());
        dev.write32(B1 + 0xd0, 1).unwrap();
    }

    let tec = 255 - decrement;
    assert_eq!(dev.read32(B1 + 0x40).unwrap() & 255, tec);
    assert_eq!(dev.bus_off(1), Ok(false));
    assert_eq!(dev.read32(B1 + 0x18).unwrap() & 1, 0);

    dev.tx_bit_error(1).unwrap();
    let enters_bo = tec + 8 >= 256;
    assert_eq!(dev.bus_off(1), Ok(enters_bo));
    assert_eq!(dev.active(1), Ok(!enters_bo));
    assert_eq!(dev.read32(B1 + 0x44).unwrap() & 0x80 != 0, enters_bo);
    assert_eq!(dev.read32(B1 + 0x18).unwrap() & 1 != 0, enters_bo);
    assert_eq!(
        dev.read32(B1 + 0x40).unwrap() & 255,
        if enters_bo { 255 } else { tec + 8 }
    );
    assert_eq!(dev.read32(B1 + 0xcc), Ok(1));
    if enters_bo {
        assert_eq!(dev.tx_bit_error(1), Err(RegisterError::State));
    }
}

#[kani::proof]
#[kani::unwind(35)]
fn fdcan_bank_bus_off_recovery_enforces_128x11_plus_integration_boundary() {
    let first = u32::from(kani::any::<u16>());
    kani::assume(first < 1419);
    let gap: u32 = kani::any();
    let last: u32 = kani::any();

    let mut dev = FdcanBank::default();
    dev.write32(B1 + 0x18, 3).unwrap();
    dev.write32(B1 + 0xc0, 1 << 16).unwrap();
    dev.write32(B1 + 0x18, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, 11).unwrap();
    dev.write32(B1 + 0xd0, 1).unwrap();

    for _ in 0..32 {
        dev.tx_bit_error(1).unwrap();
    }
    assert_eq!(dev.bus_off(1), Ok(true));
    assert_eq!(dev.read32(B1 + 0x18).unwrap() & 1, 1);

    // Clear CCCR.INIT to start Bosch M_CAN AN004 recovery (128x11 + 1x11 integration = 1419).
    dev.write32(B1 + 0x18, 0).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, first).unwrap();
    dev.observe_bits(1, CanLevel::Dominant, gap).unwrap();
    dev.observe_bits(1, CanLevel::Recessive, last).unwrap();

    let kept = if gap == 0 { first } else { first - first % 11 };
    let progress = u64::from(kept) + u64::from(last);
    assert_eq!(dev.bus_off(1), Ok(progress < 1419));
    assert_eq!(dev.active(1), Ok(progress >= 1419));
    if progress < 1419 {
        assert_eq!(
            (dev.read32(B1 + 0x40).unwrap() >> 8) & 127,
            ((progress / 11) as u32).min(127)
        );
        assert_eq!(dev.read32(B1 + 0x44).unwrap() & 0x80, 0x80);
        assert_eq!(dev.arbitrate_wire(1, None), Ok(None));
    } else {
        assert_eq!(dev.read32(B1 + 0x40).unwrap() & 0xffff, 0);
        assert_eq!(dev.read32(B1 + 0x44).unwrap() & 0xe0, 0);
        assert_eq!(
            dev.arbitrate_wire(1, None).unwrap().is_some(),
            progress >= 1420
        );
    }
}

#[kani::proof]
#[kani::unwind(4)]
fn can_bus_two_node_arbitration_selects_lowest_id_and_preserves_loser() {
    // Node 0 offers a symbolic Standard or Extended ID strictly lower than Node 1's ID;
    // also checks duplicate ID collision rejection when equal.
    let collide: bool = kani::any();
    let id_a = CanId::Standard(kani::any::<u16>() & 0x7ff);
    let id_b = if collide {
        id_a
    } else {
        CanId::Extended(kani::any::<u32>() & 0x1fff_ffff)
    };
    if !collide {
        kani::assume(id_a < id_b);
    }
    let mut a = armed_node(id_a);
    let mut b = armed_node(id_b);
    let res = CanBus::arbitrate_two((&mut a, 1), (&mut b, 1), None);
    if collide {
        assert_eq!(res, Err(RegisterError::State));
        assert_eq!(a.read32(B1 + 0xcc), Ok(1));
        assert_eq!(b.read32(B1 + 0xcc), Ok(1));
        assert_eq!(a.read32(B1 + 0xa4).unwrap() & 127, 0);
        assert_eq!(b.read32(B1 + 0xa4).unwrap() & 127, 0);
        return;
    }
    let (winner, frame) = res.unwrap().unwrap();
    assert_eq!(winner, Some(0));
    assert_eq!(frame.id, id_a);
    assert!(frame.data.is_empty());
    assert_eq!(a.read32(B1 + 0xcc), Ok(0));
    assert_eq!(b.read32(B1 + 0xcc), Ok(1));
    assert_eq!(a.read32(B1 + 0xa4).unwrap() & 127, 0);
    assert_eq!(b.read32(B1 + 0xa4).unwrap() & 127, 1);
    assert_eq!(b.read32(RAM + 0x10), Ok(ram_id_word(id_a)));
}

#[kani::proof]
#[kani::unwind(5)]
fn can_bus_three_node_arbitration_selects_globally_lowest_id_and_preserves_losers() {
    // Middle node (index 1, Standard ID) beats two Extended-ID contenders (nodes 0 and 2).
    let id_a = CanId::Extended(kani::any::<u32>() & 0x1fff_ffff);
    let id_b = CanId::Standard(kani::any::<u16>() & 0x7ff);
    let id_c = CanId::Extended(kani::any::<u32>() & 0x1fff_ffff);
    kani::assume(id_b < id_a && id_b < id_c && id_a != id_c);

    let mut a = armed_node(id_a);
    let mut b = armed_node(id_b);
    let mut c = armed_node(id_c);

    let (winner, frame) = CanBus::arbitrate_three((&mut a, 1), (&mut b, 1), (&mut c, 1), None)
        .unwrap()
        .unwrap();
    assert_eq!(winner, Some(1));
    assert_eq!(frame.id, id_b);
    assert!(frame.data.is_empty());

    assert_eq!(b.read32(B1 + 0xcc), Ok(0));
    assert_eq!(b.read32(B1 + 0xd8), Ok(1));
    assert_eq!(b.read32(B1 + 0xa4).unwrap() & 127, 0);
    for loser in [&mut a, &mut c] {
        assert_eq!(loser.read32(B1 + 0xcc), Ok(1));
        assert_eq!(loser.read32(B1 + 0xd8), Ok(0));
        assert_eq!(loser.read32(B1 + 0xa4).unwrap() & 127, 1);
        assert_eq!(loser.read32(RAM + 0x10), Ok(ram_id_word(id_b)));
    }
}
