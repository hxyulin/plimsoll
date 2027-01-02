//! Bounded DMA stream proofs, RM0468 Rev 3 §§15.3.11–14 and 15.5.5–10.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::RegisterError::{Configuration, State};
use plimsoll::stm32h723::soc::{DmaController, DmaMemory};

const CR: u32 = 0x4002_0010;
const ISR: u32 = 0x4002_0000;
const MUX: u32 = 0x4002_0800;
const PAR: u32 = 0x4001_3030;
const RAM: u32 = 0x2400_0000;
const REQUEST: u8 = 37;

struct Memory {
    bytes: [u8; 16],
    width: usize,
    writes: usize,
}

impl DmaMemory for Memory {
    fn read(&mut self, _: u32, _: &mut [u8]) -> bool {
        unreachable!("these proofs only exercise peripheral-to-memory streams");
    }

    fn write(&mut self, address: u32, data: &[u8]) -> bool {
        assert_eq!(data.len(), self.width);
        let start = (address - RAM) as usize;
        self.bytes[start..start + data.len()].copy_from_slice(data);
        self.writes += 1;
        true
    }
}

fn configure(count: u32) -> DmaController {
    let mut dma = DmaController::default();
    dma.write32(MUX, REQUEST.into()).unwrap();
    dma.write32(CR + 4, count).unwrap();
    dma.write32(CR + 8, PAR).unwrap();
    dma.write32(CR + 12, RAM).unwrap();
    dma
}

fn alternates<const FIRST: usize>() {
    let input: [u8; 2] = kani::any();
    let initial = [0; 16];
    let mut mem = Memory {
        bytes: initial,
        width: 1,
        writes: 0,
    };
    let mut expected = initial;
    let mut dma = configure(1);
    dma.write32(CR + 16, RAM + 4).unwrap();
    let dbm = 1 << 18;
    let ct = 1 << 19;
    dma.write32(CR, dbm | (FIRST as u32 * ct) | 1).unwrap();
    let mut active = FIRST;
    let mut bases = [RAM, RAM + 4];
    for (i, byte) in input.into_iter().enumerate() {
        let inactive = 1 - active;
        let active_reg = CR + 12 + 4 * active as u32;
        let inactive_reg = CR + 12 + 4 * inactive as u32;
        assert_eq!(dma.write32(active_reg, RAM + 15), Err(State));
        assert_eq!(dma.read32(active_reg), Ok(bases[active]));

        let replacement = RAM + 8 + i as u32;
        dma.write32(inactive_reg, replacement).unwrap();
        bases[inactive] = replacement;
        assert!(dma.receive_beat(REQUEST, PAR, &[byte], &mut mem).unwrap());
        expected[(bases[active] - RAM) as usize] = byte;
        assert_eq!(mem.bytes, expected);
        assert_eq!(dma.read32(CR + 4), Ok(1));
        // Verified on STM32H723VG Rev Z: NDTR = 1 raises both HTIF and TCIF (0x30).
        assert_eq!(dma.read32(ISR), Ok(0x30));
        dma.write32(ISR + 8, 0x30).unwrap();
        active = inactive;
        assert_eq!(dma.read32(CR), Ok(dbm | (active as u32 * ct) | 1));
    }
    assert_eq!(mem.writes, input.len());
}

#[kani::proof]
#[kani::unwind(18)]
fn starting_on_m0_alternates_and_protects_the_current_target() {
    alternates::<0>();
}

#[kani::proof]
#[kani::unwind(18)]
fn starting_on_m1_alternates_and_protects_the_current_target() {
    alternates::<1>();
}

#[kani::proof]
#[kani::unwind(18)]
fn packing_conserves_every_byte_in_order_including_a_short_final_word() {
    let input: [u8; 5] = kani::any();
    let initial: [u8; 16] = kani::any();
    let mut mem = Memory {
        bytes: initial,
        width: 4,
        writes: 0,
    };
    let mut dma = configure(input.len() as u32);
    dma.write32(CR + 20, 4).unwrap();
    dma.write32(CR, 0x4401).unwrap();
    for (i, byte) in input.into_iter().enumerate() {
        assert!(dma.receive_beat(REQUEST, PAR, &[byte], &mut mem).unwrap());
        assert_eq!(dma.read32(CR + 4), Ok((input.len() - i - 1) as u32));
    }

    assert_eq!(mem.writes, 2);
    assert_eq!(mem.bytes[..5], input);
    assert_eq!(mem.bytes[5..8], [0; 3]);
    assert_eq!(mem.bytes[8..], initial[8..]);
    assert_eq!(dma.read32(CR + 20), Ok(0x24));
    assert_eq!(dma.read32(CR).unwrap() & 1, 0);
    assert_ne!(dma.read32(ISR).unwrap() & 0x20, 0);
}

struct GeneralMemory {
    bytes: [u8; 32],
    expected_read_width: Option<usize>,
    expected_write_width: Option<usize>,
    reads: usize,
    writes: usize,
    bad_read: Option<u32>,
    bad_write: Option<u32>,
}

impl GeneralMemory {
    fn new(bytes: [u8; 32]) -> Self {
        Self {
            bytes,
            expected_read_width: None,
            expected_write_width: None,
            reads: 0,
            writes: 0,
            bad_read: None,
            bad_write: None,
        }
    }
}

impl DmaMemory for GeneralMemory {
    fn read(&mut self, address: u32, dst: &mut [u8]) -> bool {
        if let Some(w) = self.expected_read_width {
            assert_eq!(dst.len(), w);
        }
        if self.bad_read == Some(address) {
            return false;
        }
        let start = (address - RAM) as usize;
        dst.copy_from_slice(&self.bytes[start..start + dst.len()]);
        self.reads += 1;
        true
    }

    fn write(&mut self, address: u32, src: &[u8]) -> bool {
        if let Some(w) = self.expected_write_width {
            assert_eq!(src.len(), w);
        }
        if self.bad_write == Some(address) {
            return false;
        }
        let start = (address - RAM) as usize;
        self.bytes[start..start + src.len()].copy_from_slice(src);
        self.writes += 1;
        true
    }
}

#[inline(always)]
fn check_m2m_arbitration(pl0: u32, pl1: u32) {
    let d0: [u8; 4] = kani::any();
    let d1: [u8; 4] = kani::any();

    let mut bytes = [0xaa; 32];
    bytes[..4].copy_from_slice(&d0);
    bytes[4..8].copy_from_slice(&d1);
    let mut mem = GeneralMemory::new(bytes);
    let mut dma = DmaController::default();

    let s0 = CR;
    let s1 = CR + 0x400;
    // Stream 0 (DMA1 S0): 32-bit M2M (1 beat) verifying CIRC/DBM rejection and forced FIFO.
    dma.write32(s0 + 4, 1).unwrap();
    dma.write32(s0 + 8, RAM).unwrap();
    dma.write32(s0 + 12, RAM + 16).unwrap();
    let s0_m2m = (2 << 6) | (1 << 9) | (1 << 10) | (2 << 11) | (2 << 13) | (pl0 << 16) | 1;
    assert_eq!(dma.write32(s0, s0_m2m | (1 << 8)), Err(Configuration));
    assert_eq!(dma.write32(s0, s0_m2m | (1 << 18)), Err(Configuration));
    assert_eq!(dma.read32(s0), Ok(0));
    dma.write32(s0, s0_m2m).unwrap();
    assert_ne!(dma.read32(s0 + 20).unwrap() & 4, 0);

    // Stream 8 (DMA2 S0): 32-bit M2M (1 beat).
    let s1_m2m = (2 << 6) | (1 << 9) | (1 << 10) | (2 << 11) | (2 << 13) | (pl1 << 16) | 1;
    dma.write32(s1 + 4, 1).unwrap();
    dma.write32(s1 + 8, RAM + 4).unwrap();
    dma.write32(s1 + 12, RAM + 20).unwrap();
    dma.write32(s1, s1_m2m).unwrap();

    // Higher PL wins; equal PL favors lower global stream index (DMA1 S0 < DMA2 S0).
    let s0_wins = pl0 >= pl1;
    assert!(dma.pump_m2m(&mut mem));
    if s0_wins {
        assert_eq!(dma.read32(s0 + 4), Ok(0));
        assert_eq!(dma.read32(s1 + 4), Ok(1));
        assert_eq!(mem.bytes[16..20], d0);
        assert_eq!(mem.bytes[20..24], [0xaa; 4]);
    } else {
        assert_eq!(dma.read32(s0 + 4), Ok(1));
        assert_eq!(dma.read32(s1 + 4), Ok(0));
        assert_eq!(mem.bytes[16..20], [0xaa; 4]);
        assert_eq!(mem.bytes[20..24], d1);
    }
    assert!(dma.pump_m2m(&mut mem));
    assert!(!dma.pump_m2m(&mut mem));
    assert_eq!(mem.bytes[16..20], d0);
    assert_eq!(mem.bytes[20..24], d1);
    assert_eq!(dma.read32(s0 + 4), Ok(0));
    assert_eq!(dma.read32(s1 + 4), Ok(0));
    assert_eq!(dma.read32(ISR).unwrap() & 0x30, 0x30);
}

#[kani::proof]
#[kani::unwind(18)]
fn m2m_conserves_bytes_and_arbitrates_priority_and_stream_ties() {
    check_m2m_arbitration(2, 1); // higher PL on DMA1 S0 wins
    check_m2m_arbitration(1, 1); // equal PL tie breaks to lower global stream index
    check_m2m_arbitration(1, 2); // higher PL on DMA2 S0 wins
}

#[kani::proof]
#[kani::unwind(18)]
fn pinc_and_fifo_unpacking_realign_16_and_32_bit_beats_in_order() {
    let input: [u8; 8] = kani::any();
    let mode: u8 = kani::any();
    kani::assume(mode < 3);

    match mode {
        0 => {
            // P2M 32-bit -> 16-bit FIFO unpacking with PINC and MINC.
            let mut mem = GeneralMemory::new([0; 32]);
            mem.expected_write_width = Some(2);
            let mut dma = configure(2);
            dma.write32(CR + 20, 4).unwrap(); // DMDIS, FTH = 4 bytes
            dma.write32(CR, (1 << 13) | (2 << 11) | (1 << 10) | (1 << 9) | 1)
                .unwrap();
            assert!(
                dma.receive_beat(REQUEST, PAR, &input[0..4], &mut mem)
                    .unwrap()
            );
            // Stale peripheral address fails atomically when PINC is enabled.
            assert_eq!(
                dma.receive_beat(REQUEST, PAR, &input[4..8], &mut mem),
                Err(Configuration)
            );
            assert_eq!(dma.read32(CR + 4), Ok(1));
            assert!(
                dma.receive_beat(REQUEST, PAR + 4, &input[4..8], &mut mem)
                    .unwrap()
            );
            assert_eq!(mem.writes, 4);
            assert_eq!(mem.bytes[..8], input);
            assert_eq!(dma.read32(CR + 4), Ok(0));
            assert_ne!(dma.read32(ISR).unwrap() & 0x20, 0);
        }
        1 => {
            // M2P 32-bit -> 16-bit FIFO unpacking with PINC and MINC.
            let mut bytes = [0; 32];
            bytes[..8].copy_from_slice(&input);
            let mut mem = GeneralMemory::new(bytes);
            mem.expected_read_width = Some(4);
            let mut dma = configure(4);
            dma.write32(CR + 20, 4).unwrap();
            dma.write32(
                CR,
                (2 << 13) | (1 << 11) | (1 << 10) | (1 << 9) | (1 << 6) | 1,
            )
            .unwrap();
            let mut out = [0u8; 8];
            assert_eq!(
                dma.transmit_beat(REQUEST, PAR + 2, &mut out[0..2], &mut mem),
                Err(Configuration)
            );
            for i in 0..4usize {
                assert!(
                    dma.transmit_beat(
                        REQUEST,
                        PAR + (i as u32) * 2,
                        &mut out[2 * i..2 * i + 2],
                        &mut mem,
                    )
                    .unwrap()
                );
            }
            assert_eq!(mem.reads, 2);
            assert_eq!(out, input);
            assert_eq!(dma.read32(CR + 4), Ok(0));
            assert_ne!(dma.read32(ISR).unwrap() & 0x20, 0);
        }
        _ => {
            // M2P 16-bit -> 8-bit FIFO unpacking with PINC and MINC.
            let mut bytes = [0; 32];
            bytes[..4].copy_from_slice(&input[..4]);
            let mut mem = GeneralMemory::new(bytes);
            mem.expected_read_width = Some(2);
            let mut dma = configure(4);
            dma.write32(CR + 20, 4).unwrap();
            dma.write32(CR, (1 << 13) | (1 << 10) | (1 << 9) | (1 << 6) | 1)
                .unwrap();
            let mut out = [0u8; 4];
            for i in 0..4usize {
                assert!(
                    dma.transmit_beat(REQUEST, PAR + i as u32, &mut out[i..i + 1], &mut mem)
                        .unwrap()
                );
            }
            assert_eq!(mem.reads, 2);
            assert_eq!(out, input[..4]);
            assert_eq!(dma.read32(CR + 4), Ok(0));
        }
    }
}

#[inline(always)]
fn check_fault_isolation(is_tx: bool) {
    let bystander_data: [u8; 2] = kani::any();
    let sentinel: [u8; 4] = kani::any();

    let mut mem = GeneralMemory::new([0x55; 32]);
    let mut dma = DmaController::default();

    // Stream 0: faulting stream (P2M write fault or M2P read fault), FEIE enabled.
    let req0 = if is_tx { 38_u8 } else { 37_u8 };
    dma.write32(MUX, u32::from(req0)).unwrap();
    dma.write32(CR + 4, 2).unwrap();
    dma.write32(CR + 8, PAR).unwrap();
    dma.write32(CR + 12, RAM).unwrap();
    dma.write32(CR + 20, 4 | (1 << 7)).unwrap();
    let dir0 = if is_tx { 1 << 6 } else { 0 };
    dma.write32(CR, (2 << 13) | (2 << 11) | (1 << 10) | dir0 | 1)
        .unwrap();

    // Stream 1: independent bystander stream on request 39 (P2M, 16-bit).
    let s1 = CR + 24;
    let par1 = PAR + 16;
    dma.write32(MUX + 4, 39).unwrap();
    dma.write32(s1 + 4, 1).unwrap();
    dma.write32(s1 + 8, par1).unwrap();
    dma.write32(s1 + 12, RAM + 16).unwrap();
    let s1_cr = (1 << 13) | (1 << 11) | (1 << 10) | 1;
    dma.write32(s1, s1_cr).unwrap();

    // FEIF sets only stream 0's flag without disabling it or perturbing stream 1.
    assert!(dma.signal_fifo_error(req0));
    assert_eq!(dma.read32(ISR).unwrap() & 0x3d, 1);
    assert_eq!((dma.read32(ISR).unwrap() >> 6) & 0x3d, 0);
    assert_eq!(dma.read32(CR).unwrap() & 1, 1);
    assert_eq!(dma.read32(s1), Ok(s1_cr));
    assert_eq!(dma.read32(s1 + 4), Ok(1));
    dma.write32(ISR + 8, 1).unwrap();
    assert_eq!(dma.read32(ISR), Ok(0));

    // Bus fault raises TEIF on stream 0, disables it, clears FIFO, and preserves stream 1.
    if is_tx {
        mem.bad_read = Some(RAM);
        let mut dst = sentinel;
        assert!(!dma.transmit_beat(req0, PAR, &mut dst, &mut mem).unwrap());
        assert_eq!(dst, sentinel);
    } else {
        mem.bad_write = Some(RAM);
        assert!(dma.receive_beat(req0, PAR, &sentinel, &mut mem).unwrap());
        assert_eq!(mem.bytes[..4], [0x55; 4]);
    }
    assert_eq!(dma.read32(ISR).unwrap() & 0x3d, 8);
    assert_eq!((dma.read32(ISR).unwrap() >> 6) & 0x3d, 0);
    assert_eq!(dma.read32(CR).unwrap() & 1, 0);
    assert_eq!(dma.read32(CR + 4), Ok(2));
    assert_eq!(dma.read32(CR + 20).unwrap() & 0x38, 0x20);

    // Bystander stream 1 is intact and completes its transfer cleanly.
    assert_eq!(dma.read32(s1), Ok(s1_cr));
    assert_eq!(dma.read32(s1 + 4), Ok(1));
    assert_eq!(mem.bytes[16..18], [0x55; 2]);
    assert!(
        dma.receive_beat(39, par1, &bystander_data, &mut mem)
            .unwrap()
    );
    assert_eq!(mem.bytes[16..18], bystander_data);
    assert_eq!((dma.read32(ISR).unwrap() >> 6) & 0x3d, 0x30);
    assert_eq!(dma.read32(ISR).unwrap() & 0x3d, 8);
}

#[kani::proof]
#[kani::unwind(18)]
fn teif_and_feif_faults_isolate_streams_without_corrupting_bystanders() {
    check_fault_isolation(false);
}
