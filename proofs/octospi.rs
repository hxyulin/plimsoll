//! RM0468 Rev 3 §§25.4.8, 25.7.1–10 and 25.7.14–17.
//! OCTOSPI indirect write/read byte conservation, busy config rejection and unmodeled FMODE guard.
//! Note: Plimsoll's OctoSpi excludes automatic status-polling mode (FMODE=10 / SMF) and
//! memory-mapped mode (FMODE=11), rejecting both atomically with RegisterError::Configuration.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{OctoSpi, OctoSpiPhase, RegisterError};

const CR: u32 = 0x00;
const DCR1: u32 = 0x08;
const DCR2: u32 = 0x0c;
const SR: u32 = 0x20;
const FCR: u32 = 0x24;
const DLR: u32 = 0x40;
const AR: u32 = 0x48;
const DR: u32 = 0x50;
const CCR: u32 = 0x100;
const IR: u32 = 0x110;

const EN: u32 = 1;
const READ: u32 = 1 << 28;
const TCF: u32 = 2;
const BUSY: u32 = 32;

fn check_indirect_write(quad_data: bool, prescaler: u32) {
    const LEN: usize = 1;
    let payload: [u8; LEN] = kani::any();
    let opcode: u8 = kani::any();

    let (data_mode, data_lines): (u32, u32) = if quad_data { (3, 4) } else { (1, 1) };
    let byte_clocks = if quad_data { 2 } else { 8 } * (prescaler + 1);
    let header_clocks = 8 * (prescaler + 1);

    let mut bus = OctoSpi::default();
    bus.write32(CR, EN).unwrap();
    bus.write32(DCR2, prescaler).unwrap();
    bus.write32(CCR, (data_mode << 24) | 1).unwrap();
    bus.write32(DLR, (LEN - 1) as u32).unwrap();
    bus.write32(IR, u32::from(opcode)).unwrap();
    assert_eq!(bus.read32(SR).unwrap() & (BUSY | TCF), 0);

    bus.write8(DR, payload[0]).unwrap();
    assert_eq!(bus.read32(SR).unwrap() & BUSY, BUSY);
    // Writing past DLR + 1 before wire progress is rejected.
    assert_eq!(bus.write8(DR, kani::any()), Err(RegisterError::State));

    let total_clocks = header_clocks + (LEN as u32) * byte_clocks;
    bus.advance_kernel_clocks(total_clocks);
    assert_eq!(bus.read32(SR).unwrap() & (BUSY | TCF), TCF);
    assert!(bus.pending().is_none());
    let done = bus.take_completed().unwrap();
    assert!(!done.read);
    assert_eq!(done.data_len, LEN as u32);
    assert_eq!(done.data_lines, data_lines as u8);
    assert_eq!(
        done.instruction,
        Some(OctoSpiPhase {
            value: u32::from(opcode),
            bytes: 1,
            lines: 1,
        })
    );
    assert_eq!(done.write_data.len(), LEN);
    assert_eq!(done.write_data[0], payload[0]);
}

#[kani::proof]
#[kani::unwind(5)]
fn indirect_write_conserves_bytes_in_order_and_sets_tcf_on_last_byte() {
    check_indirect_write(true, 1);
}

fn check_indirect_read(quad_data: bool, prescaler: u32) {
    const LEN: usize = 3;
    let reply: [u8; LEN] = kani::any();
    let opcode: u8 = kani::any();

    let data_mode: u32 = if quad_data { 3 } else { 1 };
    let byte_clocks = if quad_data { 2 } else { 8 } * (prescaler + 1);
    let header_clocks = 8 * (prescaler + 1);

    let mut bus = OctoSpi::default();
    bus.write32(CR, READ | EN).unwrap();
    bus.write32(DCR2, prescaler).unwrap();
    bus.write32(CCR, (data_mode << 24) | 1).unwrap();
    bus.write32(DLR, (LEN - 1) as u32).unwrap();
    bus.write32(IR, u32::from(opcode)).unwrap();
    assert_eq!(bus.read32(SR).unwrap() & BUSY, BUSY);

    bus.supply_read(&reply).unwrap();
    bus.advance_kernel_clocks(header_clocks + (LEN as u32) * byte_clocks);
    // Wire finished (TCF=1) but BUSY stays set while unread FIFO bytes remain.
    let sr = bus.read32(SR).unwrap();
    assert_eq!(sr & (BUSY | TCF), BUSY | TCF);
    assert_eq!((sr >> 8) & 0x3f, LEN as u32);

    assert_eq!(bus.read8(DR), Ok(reply[0]));
    assert_eq!(bus.read32(SR).unwrap() & BUSY, BUSY);
    assert_eq!(bus.read8(DR), Ok(reply[1]));
    assert_eq!(bus.read32(SR).unwrap() & BUSY, BUSY);
    assert_eq!(bus.read8(DR), Ok(reply[2]));
    assert_eq!(bus.read32(SR).unwrap() & (BUSY | TCF), TCF);

    assert_eq!(bus.read8(DR), Err(RegisterError::State));
    bus.write32(FCR, TCF).unwrap();
    assert_eq!(bus.read32(SR).unwrap() & (BUSY | TCF), 0);
}

#[kani::proof]
#[kani::unwind(6)]
fn indirect_read_conserves_bytes_and_holds_busy_until_fifo_drains() {
    check_indirect_read(false, 0);
    check_indirect_read(false, 1);
    check_indirect_read(true, 0);
    check_indirect_read(true, 1);
}

#[kani::proof]
#[kani::unwind(6)]
fn config_writes_while_busy_and_unmodeled_fmodes_reject_atomically() {
    let mut bus = OctoSpi::default();
    bus.write32(DCR1, 0x0016_0000).unwrap(); // DEVSIZE = 22 -> 8 MiB (0x80_0000 bytes)
    bus.write32(CR, READ | EN).unwrap();
    bus.write32(CCR, 0x0100_2101).unwrap(); // 1-line 1B instr, 1-line 3B addr, 1-line data
    bus.write32(DLR, 0).unwrap();
    bus.write32(IR, 0x05).unwrap();

    // Auto-polling (FMODE=10) and memory-mapped (FMODE=11) are excluded and rejected atomically.
    let fmode: u32 = if kani::any() { 2 } else { 3 };
    let idle_cr = bus.read32(CR).unwrap();
    let idle_ar = bus.read32(AR).unwrap();
    assert_eq!(
        bus.write32(CR, (fmode << 28) | EN),
        Err(RegisterError::Configuration)
    );
    assert_eq!(bus.read32(CR), Ok(idle_cr));
    assert!(bus.pending().is_none());

    // An address exceeding DEVSIZE is rejected atomically without mutating AR or starting.
    let oob_addr: u32 = kani::any();
    kani::assume((0x80_0000..=0xff_ffff).contains(&oob_addr));
    assert_eq!(bus.write32(AR, oob_addr), Err(RegisterError::Configuration));
    assert_eq!(bus.read32(AR), Ok(idle_ar));
    assert!(bus.pending().is_none());

    // Start a 1-byte read and test busy rejection both on the wire and with unread FIFO data.
    let byte: u8 = kani::any();
    bus.write32(AR, 0).unwrap();
    bus.supply_read(&[byte]).unwrap();
    let fifo_only_stage: bool = kani::any();
    if fifo_only_stage {
        bus.advance_kernel_clocks(40); // 8 instr + 24 addr + 8 data
        assert!(bus.pending().is_none());
    }
    assert_eq!(bus.read32(SR).unwrap() & BUSY, BUSY);

    let offsets = [0, 8, 12, 16, 20, 0x40, 0x48, 0x100, 0x108, 0x110, 0x120];
    let idx: usize = kani::any();
    kani::assume(idx < offsets.len());
    let off = offsets[idx];
    let before_val = bus.read32(off).unwrap();
    let before_sr = bus.read32(SR).unwrap();
    assert_eq!(bus.write32(off, kani::any()), Err(RegisterError::State));
    assert_eq!(bus.read32(off), Ok(before_val));
    assert_eq!(bus.read32(SR), Ok(before_sr));
}
