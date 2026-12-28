//! Bounded DMA stream proofs, RM0468 Rev 3 §§15.3.11–14 and 15.5.5–10.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::RegisterError::State;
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
