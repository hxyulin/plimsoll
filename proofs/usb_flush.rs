//! RM0468 Rev 3 §§62.14.5, 62.14.55–61, 62.15.6. Full-speed bulk transfers in PIO mode.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{RegisterError, UsbOtgHs};

const BULK: u32 = (2 << 18) | (1 << 15);
const EPENA: u32 = 1 << 31;
const EPDIS: u32 = 1 << 30;
const SD1PID: u32 = 1 << 29;
const SD0PID: u32 = 1 << 28;
const SNAK: u32 = 1 << 27;
const CNAK: u32 = 1 << 26;
const NAK: u32 = 1 << 17;
const DATA1: u32 = 1 << 16;
const PACKET: u32 = 1 << 19;
const SGONAK: u32 = 1 << 9;
const CGONAK: u32 = 1 << 10;
const GOUTNAKEFF: u32 = 1 << 7;
const EPDISD: u32 = 1 << 1;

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

#[kani::proof]
#[kani::unwind(20)]
fn global_out_nak_gates_non_setup_out_tears_down_ep_and_rejects_invalid_writes() {
    let ep = 1_u32;
    let mps = 64_u32;
    let len = u32::from(kani::any::<u8>());
    kani::assume(len <= 4);
    let bad_tsiz: u32 = kani::any();
    kani::assume(bad_tsiz & !((0x3ff << 19) | (PACKET - 1)) != 0);
    let bad_ep0_tsiz: u32 = kani::any();
    kani::assume(
        bad_ep0_tsiz & !((3 << 29) | PACKET | 0x7f) != 0 || (bad_ep0_tsiz & (PACKET - 1)) > 64,
    );

    let mut usb = connected();
    let ctl = 0xb00 + 32 * ep;
    let config = BULK | mps;
    usb.write32(0xb10, 1 << 29).unwrap();
    usb.write32(ctl + 16, PACKET | mps).unwrap();
    usb.write32(ctl, config | EPENA | CNAK).unwrap();

    // Simultaneous SGONAK | CGONAK is rejected atomically without altering GOUTNAKEFF.
    assert_eq!(
        usb.write32(0x804, SGONAK | CGONAK),
        Err(RegisterError::Configuration)
    );
    assert_eq!(usb.read32(0x804), Ok(0));
    assert_eq!(usb.read32(0x14).unwrap() & GOUTNAKEFF, 0);

    // SGONAK is a write-only strobe that latches GINTSTS.GOUTNAKEFF and blocks non-SETUP OUT.
    usb.write32(0x804, SGONAK).unwrap();
    assert_eq!(usb.read32(0x804), Ok(0));
    assert_eq!(usb.read32(0x14).unwrap() & GOUTNAKEFF, GOUTNAKEFF);
    let payload = [0x11, 0x22, 0x33, 0x44];
    assert_eq!(
        usb.deliver_out(ep as usize, &payload[..len as usize]),
        Err(RegisterError::State)
    );
    assert_eq!(usb.read32(0x1c), Ok(0));
    assert_eq!(usb.read32(ctl + 16), Ok(PACKET | mps));
    assert_ne!(usb.read32(ctl).unwrap() & EPENA, 0);

    // SETUP packets bypass global OUT NAK while GOUTNAKEFF stays asserted.
    usb.deliver_setup([0x80, 6, 0, 1, 0, 0, 8, 0]).unwrap();
    assert_eq!(usb.read32(0xb10), Ok(0));
    usb.write32(0x10, 0x10).unwrap();

    // Invalid DOEPTSIZ and contradictory DCTL writes while enabled fail atomically.
    assert_eq!(usb.write32(ctl + 16, PACKET | 4), Err(RegisterError::State));
    assert_eq!(
        usb.write32(ctl + 16, bad_tsiz),
        Err(RegisterError::Configuration)
    );
    assert_eq!(usb.read32(ctl + 16), Ok(PACKET | mps));
    assert_eq!(
        usb.write32(0x804, SGONAK | CGONAK),
        Err(RegisterError::Configuration)
    );
    assert_eq!(usb.read32(0x14).unwrap() & GOUTNAKEFF, GOUTNAKEFF);

    // RM0468 §62.15.6 active OUT teardown: EPDIS -> EPDISD -> CGONAK.
    usb.write32(ctl, config | SNAK | EPDIS).unwrap();
    assert_eq!(usb.read32(ctl).unwrap() & EPENA, 0);
    assert_ne!(usb.read32(ctl).unwrap() & NAK, 0);
    assert_ne!(usb.read32(ctl + 8).unwrap() & EPDISD, 0);
    usb.write32(ctl + 8, EPDISD).unwrap();
    assert_eq!(usb.read32(ctl + 8).unwrap() & EPDISD, 0);

    // Reserved DOEPTSIZ bits still fail atomically after disable on both EP0 and EPx.
    assert_eq!(
        usb.write32(ctl + 16, bad_tsiz),
        Err(RegisterError::Configuration)
    );
    assert_eq!(usb.read32(ctl + 16), Ok(PACKET | mps));
    assert_eq!(
        usb.write32(0xb10, bad_ep0_tsiz),
        Err(RegisterError::Configuration)
    );
    assert_eq!(usb.read32(0xb10), Ok(0));

    // CGONAK clears GOUTNAKEFF and permits re-arming and OUT delivery.
    usb.write32(0x804, CGONAK).unwrap();
    assert_eq!(usb.read32(0x804), Ok(0));
    assert_eq!(usb.read32(0x14).unwrap() & GOUTNAKEFF, 0);
    usb.write32(ctl + 16, PACKET | mps).unwrap();
    usb.write32(ctl, config | EPENA | CNAK).unwrap();
    usb.deliver_out(ep as usize, &payload[..len as usize])
        .unwrap();
    assert_eq!(usb.read32(ctl + 16), Ok(mps - len));
}

#[kani::proof]
#[kani::unwind(20)]
fn sd0pid_and_sd1pid_control_data_toggle_on_nonzero_endpoints_and_reject_both() {
    let ep = 1_u32;
    let start_data1: bool = kani::any();
    let out_cmd: u8 = kani::any();
    kani::assume(out_cmd < 3);
    let in_reset_pid: bool = kani::any();

    // Non-zero OUT endpoint: SD0PID (bit 28) and SD1PID (bit 29) control DPID (bit 16).
    let mut usb = connected();
    let octl = 0xb00 + 32 * ep;
    let ocfg = BULK | 64;
    let init_pid = if start_data1 { SD1PID } else { SD0PID };
    usb.write32(octl, ocfg | init_pid).unwrap();
    assert_eq!(usb.read32(octl).unwrap() & DATA1 != 0, start_data1);

    let before_out = usb.read32(octl).unwrap();
    assert_eq!(
        usb.write32(octl, ocfg | SD0PID | SD1PID),
        Err(RegisterError::Configuration)
    );
    assert_eq!(usb.read32(octl), Ok(before_out));

    let cmd_bits = match out_cmd {
        1 => SD0PID,
        2 => SD1PID,
        _ => 0,
    };
    let pid1 = match out_cmd {
        1 => false,
        2 => true,
        _ => start_data1,
    };
    usb.write32(octl + 16, PACKET | 4).unwrap();
    usb.write32(octl, ocfg | EPENA | CNAK | cmd_bits).unwrap();
    assert_eq!(usb.read32(octl).unwrap() & DATA1 != 0, pid1);

    usb.deliver_out(ep as usize, &[1, 2, 3, 4]).unwrap();
    let s1 = usb.read32(0x20).unwrap();
    assert_eq!(s1 & DATA1 != 0, pid1);
    usb.read32(0x1000).unwrap();
    usb.read32(0x20).unwrap();
    assert_eq!(usb.read32(octl).unwrap() & DATA1 != 0, !pid1);

    // Non-zero IN endpoint (fresh instance to keep CBMC FIFO state compact): SD0PID resets
    // DATA0, take_in toggles DPID, and bit 29 / SD0PID|SD1PID fail atomically.
    let mut usb_in = connected();
    let ictl = 0x900 + 32 * ep;
    let icfg = BULK | (ep << 22) | 64;
    usb_in.write32(0x1000 * (ep + 1), 0x1234_5678).unwrap();
    usb_in.write32(ictl + 16, PACKET | 4).unwrap();
    usb_in.write32(ictl, icfg | EPENA | CNAK | SD0PID).unwrap();
    assert_eq!(usb_in.read32(ictl).unwrap() & DATA1, 0);

    let before_in = usb_in.read32(ictl).unwrap();
    assert_eq!(
        usb_in.write32(ictl, icfg | SD1PID),
        Err(RegisterError::Configuration)
    );
    assert_eq!(
        usb_in.write32(ictl, icfg | SD0PID | SD1PID),
        Err(RegisterError::Configuration)
    );
    assert_eq!(usb_in.read32(ictl), Ok(before_in));

    assert_eq!(
        usb_in.take_in(ep as usize),
        Some(vec![0x78, 0x56, 0x34, 0x12])
    );
    assert_eq!(usb_in.read32(ictl).unwrap() & DATA1, DATA1);

    let in_pid_bit = if in_reset_pid { SD0PID } else { 0 };
    usb_in.write32(ictl, icfg | in_pid_bit).unwrap();
    assert_eq!(usb_in.read32(ictl).unwrap() & DATA1 != 0, !in_reset_pid);
}
