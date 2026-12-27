//! RM0468 Rev 3 §§62.14.5, 62.14.55–61, 62.15.6. Full-speed bulk transfers in PIO mode.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{RegisterError, UsbOtgHs};

const BULK: u32 = (2 << 18) | (1 << 15);
const EPENA: u32 = 1 << 31;
const EPDIS: u32 = 1 << 30;
const SNAK: u32 = 1 << 27;
const CNAK: u32 = 1 << 26;
const PACKET: u32 = 1 << 19;

#[kani::proof]
#[kani::unwind(11)]
fn tx_fifo_flush_rejects_atomically_while_bound_in_endpoint_is_enabled() {
    let ep = usize::from(kani::any::<u8>() & 7) + 1;
    let fifo = u32::from(kani::any::<u8>() & 7) + 1;
    let flush_all: bool = kani::any();
    // Queue before binding so the model's default one-to-one FIFO routing applies.
    let mut usb = UsbOtgHs::default();
    for n in 0..=8 {
        usb.write32(0x1000 * (n + 1), 0xdead_beef).unwrap();
    }
    for n in 1..=8 {
        if ep == n {
            return flush_endpoint(&mut usb, n as u32, fifo, flush_all);
        }
    }
    unreachable!()
}

fn flush_endpoint(usb: &mut UsbOtgHs, ep: u32, fifo: u32, flush_all: bool) {
    let ctl = 0x900 + 32 * ep;
    let config = BULK | (fifo << 22) | 64;
    let target = if flush_all { 16 } else { fifo };
    let flush = (target << 6) | 0x20;

    usb.write32(ctl + 16, PACKET | 4).unwrap();
    usb.write32(ctl, config | EPENA | CNAK).unwrap();
    assert_eq!(usb.read32(ctl + 24), Ok(511));
    assert_eq!(usb.write32(0x10, flush), Err(RegisterError::State));
    assert_eq!(usb.read32(ctl + 24), Ok(511));
    assert_eq!(usb.read32(0x918), Ok(511));

    usb.write32(ctl, config | SNAK).unwrap();
    assert_ne!(usb.read32(ctl + 8).unwrap() & (1 << 6), 0);
    assert_ne!(usb.read32(ctl).unwrap() & EPENA, 0);
    assert_eq!(usb.write32(0x10, flush), Err(RegisterError::State));
    usb.write32(ctl, config | SNAK | EPDIS).unwrap();
    assert_eq!(usb.read32(ctl).unwrap() & EPENA, 0);
    assert_ne!(usb.read32(ctl + 8).unwrap() & 2, 0);
    assert_eq!(usb.read32(ctl + 24), Ok(511));
    usb.write32(0x10, flush).unwrap();
    assert_eq!(usb.read32(ctl + 24), Ok(512));
    assert_eq!(usb.read32(0x918), Ok(if flush_all { 512 } else { 511 }));
}

fn connected() -> UsbOtgHs {
    let mut usb = UsbOtgHs::default();
    usb.write32(0, 0xc0).unwrap();
    usb.write32(0x0c, 0x4000_1440).unwrap();
    usb.write32(0x38, 0x10000).unwrap();
    usb.write32(0x800, 3).unwrap();
    usb.write32(0x804, 0).unwrap();
    usb.bus_reset().unwrap();
    usb
}

fn transfer() -> (u32, u32, u32) {
    let mps = 8_u32 << (kani::any::<u8>() & 3);
    let pktcnt = u32::from(kani::any::<u8>());
    let xfrsiz = u32::from(kani::any::<u8>());
    kani::assume((1..=3).contains(&pktcnt) && xfrsiz <= 200);
    (mps, pktcnt, xfrsiz)
}

#[kani::proof]
#[kani::unwind(20)]
fn multi_packet_in_and_out_size_bounds_and_short_termination() {
    let (mps, pktcnt, xfrsiz) = transfer();
    let mut usb = connected();
    let size = pktcnt * PACKET + xfrsiz;
    // Prime the RX queue at a fixed capacity before varying the incoming length.
    usb.write32(0xb50, PACKET | 64).unwrap();
    usb.write32(0xb40, BULK | 64 | EPENA | CNAK).unwrap();
    usb.deliver_out(2, &[0; 64]).unwrap();
    usb.write32(0x10, 0x10).unwrap();
    let ctl = BULK | mps | EPENA | CNAK;
    usb.write32(0x930, size).unwrap();
    usb.write32(0xb30, size).unwrap();
    let input = usb.write32(0x920, ctl | (1 << 22));
    let output = usb.write32(0xb20, ctl);
    if xfrsiz > pktcnt * mps {
        assert_eq!(input, Err(RegisterError::Configuration));
        assert_eq!(output, Err(RegisterError::Configuration));
        return;
    }
    input.unwrap();
    output.unwrap();

    // Each legal remaining size is also an initial state for the next packet.
    let len = u32::from(kani::any::<u8>());
    kani::assume(len <= mps && len <= xfrsiz);
    let done = len < mps || pktcnt == 1;
    usb.deliver_out(1, &[0xa5; 64][..len as usize]).unwrap();
    assert_eq!(usb.read32(0xb30), Ok(size - PACKET - len));
    assert_eq!(usb.read32(0xb20).unwrap() & (1 << 17) != 0, done);
    let status = usb.read32(0x20).unwrap();
    assert_eq!(status >> 17, 2);
    assert_eq!((status >> 4) & 0x7ff, len);
    for _ in 0..len.div_ceil(4) {
        usb.read32(0x1000).unwrap();
    }
    assert_eq!(usb.read32(0xb28).unwrap() & 1, 0);
    assert_eq!(usb.read32(0x20), Ok(if done { (3 << 17) | 1 } else { 0 }));
    assert_eq!(usb.read32(0xb28).unwrap() & 1 != 0, done);
    assert_eq!(usb.read32(0xb20).unwrap() & EPENA == 0, done);
}

#[kani::proof]
#[kani::unwind(65)]
fn each_in_packet_conserves_bytes_and_only_the_last_ack_sets_xfrc() {
    let (mps, pktcnt, xfrsiz) = transfer();
    kani::assume(xfrsiz <= pktcnt * mps);
    let mut usb = connected();
    let size = pktcnt * PACKET + xfrsiz;
    // Queue one maximum-size packet. DTXFSTS counts whole words including tail padding.
    for _ in 0..16 {
        usb.write32(0x2000, 0).unwrap();
    }
    usb.write32(0x930, size).unwrap();
    usb.write32(0x920, BULK | mps | (1 << 22) | EPENA | CNAK)
        .unwrap();
    let packet = usb.take_in(1).unwrap();
    let len = mps.min(xfrsiz);
    assert_eq!(packet.len(), len as usize);
    assert_eq!(usb.read32(0x938), Ok(496 + len.div_ceil(4)));
    assert_eq!(usb.read32(0x930), Ok(size - PACKET - len));
    assert_eq!(usb.read32(0x928).unwrap() & 1 != 0, pktcnt == 1);
    assert_eq!(usb.read32(0x920).unwrap() & EPENA == 0, pktcnt == 1);
}
