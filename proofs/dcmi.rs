//! RM0468 Rev 3 §§36.3.5–8, 36.3.10–11, 36.4 and 36.5.1–11.
//! DCMI capture/enable gating, 32-bit FIFO pixel packing and OVR/FRAME interrupt invariants.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Dcmi, RegisterError};

const CR: u32 = 0x00;
const SR: u32 = 0x04;
const RIS: u32 = 0x08;
const IER: u32 = 0x0c;
const MIS: u32 = 0x10;
const ICR: u32 = 0x14;
const ESCR: u32 = 0x18;
const ESUR: u32 = 0x1c;
const CWSTRT: u32 = 0x20;
const CWSIZE: u32 = 0x24;
const DR: u32 = 0x28;

const CAPTURE: u32 = 1;
const SNAPSHOT: u32 = 2;
const HSPOL: u32 = 0x40;
const VSPOL: u32 = 0x80;
const ENABLE: u32 = 1 << 14;
const FNE: u32 = 4;
const FRAME: u32 = 1;
const OVR: u32 = 2;
const VSYNC: u32 = 8;
const LINE: u32 = 16;

fn check_capture_gating(snapshot: bool) {
    let mut dcmi = Dcmi::default();

    // CAPTURE without ENABLE is rejected atomically.
    assert_eq!(dcmi.write32(CR, CAPTURE), Err(RegisterError::State));
    assert_eq!(dcmi.read32(CR), Ok(0));

    // Sync edges are ignored while ENABLE=0.
    let hsync: bool = kani::any();
    let vsync: bool = kani::any();
    dcmi.set_sync_levels(hsync, vsync);
    assert_eq!(dcmi.read32(SR), Ok(0));
    assert_eq!(dcmi.read32(RIS), Ok(0));

    // Verify HSPOL/VSPOL edge latching on a dedicated instance so CR stays concrete for feed_frame.
    let mut sync_dcmi = Dcmi::default();
    let hspol: bool = kani::any();
    let vspol: bool = kani::any();
    let pol = if hspol { HSPOL } else { 0 } | if vspol { VSPOL } else { 0 };
    sync_dcmi.write32(CR, ENABLE | pol).unwrap();
    sync_dcmi.set_sync_levels(hspol, vspol);
    assert_eq!(sync_dcmi.read32(SR), Ok(3));
    assert_eq!(sync_dcmi.read32(RIS), Ok(LINE | VSYNC));
    sync_dcmi.write32(ICR, LINE | VSYNC).unwrap();
    assert_eq!(sync_dcmi.read32(RIS), Ok(0));

    // feed_frame fails while CAPTURE=0, even when ENABLE=1.
    let base_cr = ENABLE | if snapshot { SNAPSHOT } else { 0 };
    dcmi.write32(CR, base_cr).unwrap();
    assert_eq!(dcmi.feed_frame(4, 1, &[0; 4]), Err(RegisterError::State));

    // Arm capture; config registers cannot be mutated while CAPTURE=1.
    dcmi.write32(CR, base_cr | CAPTURE).unwrap();
    for (locked_off, mask) in [
        (ESCR, u32::MAX),
        (ESUR, u32::MAX),
        (CWSTRT, 0x1fff_3fff),
        (CWSIZE, 0x3fff_3fff),
    ] {
        let prev = dcmi.read32(locked_off).unwrap();
        let val = kani::any::<u32>() & mask;
        assert_eq!(dcmi.write32(locked_off, val), Err(RegisterError::State));
        assert_eq!(dcmi.read32(locked_off), Ok(prev));
    }

    // Changing CR flags other than clearing CAPTURE fails while CAPTURE=1.
    assert_eq!(
        dcmi.write32(CR, (base_cr ^ HSPOL) | CAPTURE),
        Err(RegisterError::State)
    );

    // Frame delivery clears CAPTURE iff SNAPSHOT is selected.
    let frame: [u8; 4] = kani::any();
    dcmi.feed_frame(4, 1, &frame).unwrap();
    assert_eq!(dcmi.read32(CR).unwrap() & CAPTURE != 0, !snapshot);
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, FNE);

    // Disabling ENABLE flushes FIFO and clears sync state.
    dcmi.write32(CR, 0).unwrap();
    assert_eq!(dcmi.read32(SR), Ok(0));
    assert_eq!(dcmi.read32(DR), Err(RegisterError::State));
}

#[kani::proof]
#[kani::unwind(6)]
fn capture_and_enable_gate_sync_frames_and_config_writes() {
    check_capture_gating(false);
    check_capture_gating(true);
}

#[kani::proof]
#[kani::unwind(6)]
fn fifo_packs_8_bit_pixels_into_32_bit_words() {
    let raw: [u8; 8] = kani::any();
    let mut dcmi = Dcmi::default();
    dcmi.write32(CR, ENABLE | CAPTURE).unwrap();
    dcmi.feed_frame(4, 2, &raw).unwrap();

    assert_eq!(dcmi.read32(RIS).unwrap() & (FRAME | OVR), FRAME);
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, FNE);
    assert_eq!(
        dcmi.read32(DR),
        Ok(u32::from_le_bytes([raw[0], raw[1], raw[2], raw[3]]))
    );
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, FNE);
    assert_eq!(
        dcmi.read32(DR),
        Ok(u32::from_le_bytes([raw[4], raw[5], raw[6], raw[7]]))
    );
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, 0);
    assert_eq!(dcmi.read32(DR), Err(RegisterError::State));
}

fn check_wide_pixel_packing(edm: u32) {
    let raw: [u8; 4] = kani::any();

    let mut dcmi = Dcmi::default();
    dcmi.write32(CR, ENABLE | CAPTURE | (edm << 10)).unwrap();
    dcmi.feed_frame(2, 1, &raw).unwrap();

    let bits = 8 + 2 * edm;
    let mask = (1u32 << bits) - 1;
    let p0 = u32::from(u16::from_le_bytes([raw[0], raw[1]])) & mask;
    let p1 = u32::from(u16::from_le_bytes([raw[2], raw[3]])) & mask;
    let expected = p0 | (p1 << 16);

    assert_eq!(dcmi.read32(RIS).unwrap() & (FRAME | OVR), FRAME);
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, FNE);
    assert_eq!(dcmi.read32(DR), Ok(expected));
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, 0);
    assert_eq!(dcmi.read32(DR), Err(RegisterError::State));
}

#[kani::proof]
#[kani::unwind(6)]
fn fifo_packs_10_12_and_14_bit_pixels_with_high_bit_masking() {
    check_wide_pixel_packing(1);
    check_wide_pixel_packing(2);
    check_wide_pixel_packing(3);
}

#[kani::proof]
#[kani::unwind(12)]
fn overrun_discards_frame_clears_fifo_and_preserves_mis_invariant() {
    let ier: u32 = kani::any::<u32>() & 0x1f;
    let mut dcmi = Dcmi::default();
    dcmi.write32(IER, ier).unwrap();
    dcmi.write32(CR, ENABLE | CAPTURE).unwrap();

    // First frame queues 4 words (16 bytes), setting FRAME without OVR.
    let frame1 = [0x11u8; 16];
    dcmi.feed_frame(4, 4, &frame1).unwrap();
    let ris1 = dcmi.read32(RIS).unwrap();
    assert_eq!(ris1 & (FRAME | OVR), FRAME);
    assert_eq!(dcmi.read32(MIS), Ok(ris1 & ier));
    assert_eq!(dcmi.interrupt_pending(), ris1 & ier != 0);
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, FNE);

    // Clear FRAME and LINE/VSYNC before the second frame.
    dcmi.write32(ICR, FRAME | LINE | VSYNC).unwrap();
    assert_eq!(dcmi.read32(RIS), Ok(0));

    // Second frame adds 5 words (4 + 5 = 9 > 8): OVR sets, FRAME does NOT set, FIFO empties.
    let frame2 = [0x22u8; 20];
    dcmi.feed_frame(4, 5, &frame2).unwrap();
    let ris2 = dcmi.read32(RIS).unwrap();
    assert_eq!(ris2 & (FRAME | OVR), OVR);
    assert_eq!(dcmi.read32(MIS), Ok(ris2 & ier));
    assert_eq!(dcmi.interrupt_pending(), ris2 & ier != 0);
    assert_eq!(dcmi.read32(SR).unwrap() & FNE, 0);
    assert_eq!(dcmi.read32(DR), Err(RegisterError::State));

    // Clearing OVR via ICR updates MIS and interrupt_pending cleanly.
    dcmi.write32(ICR, OVR).unwrap();
    let ris3 = dcmi.read32(RIS).unwrap();
    assert_eq!(ris3 & OVR, 0);
    assert_eq!(dcmi.read32(MIS), Ok(ris3 & ier));
    assert_eq!(dcmi.interrupt_pending(), ris3 & ier != 0);
}
