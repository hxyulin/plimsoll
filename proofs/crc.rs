//! RM0468 Rev 3 §§21.3.3, 21.4.1–5. One DR write from the reset seed, no final XOR.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{CrcUnit, RegisterError};

// Keep the remainder left-aligned and divide the input stream most significant bit first.
fn reference(input: u32, bits: u32, width: u32, polynomial: u32, rev_out: bool) -> u32 {
    let shift = 32 - width;
    let mut remainder = u32::MAX << shift;
    let mut stream = input << (32 - bits);
    for _ in 0..bits {
        let subtract = (remainder ^ stream) >> 31 != 0;
        remainder <<= 1;
        if subtract {
            remainder ^= polynomial << shift;
        }
        stream <<= 1;
    }
    if rev_out {
        remainder.reverse_bits()
    } else {
        remainder >> shift
    }
}

fn configured() -> (CrcUnit, u32, u32, u32, bool) {
    let size: u32 = kani::any();
    let rev_in: u32 = kani::any();
    let rev_out: bool = kani::any();
    kani::assume(size <= 3 && rev_in <= 3);
    let (width, polynomial) = match size {
        0 => (32, 0x04c1_1db7),
        1 => (16, 0x1021),
        2 => (8, 0x07),
        _ => (7, 0x09),
    };
    let mut crc = CrcUnit::default();
    if size != 0 {
        crc.write32(0x14, polynomial).unwrap();
    }
    let control = (size << 3) | (rev_in << 5) | (u32::from(rev_out) << 7);
    crc.write32(8, control).unwrap();
    (crc, width, polynomial, rev_in, rev_out)
}

#[kani::proof]
#[kani::unwind(33)]
fn hardware_crc_matches_bitwise_reference_for_all_polynomial_widths_and_reversals() {
    let word: u32 = kani::any();
    let (mut crc, width, polynomial, rev_in, rev_out) = configured();
    let input = match rev_in {
        0 => word,
        1 => word.reverse_bits().swap_bytes(),
        2 => word.reverse_bits().rotate_left(16),
        _ => word.reverse_bits(),
    };
    crc.write32(0, word).unwrap();
    assert_eq!(
        crc.read32(0),
        Ok(reference(input, 32, width, polynomial, rev_out))
    );
}

#[kani::proof]
#[kani::unwind(9)]
fn a_byte_matches_the_reference_or_rejects_a_wider_reversal_without_mutation() {
    let byte: u8 = kani::any();
    let (mut crc, width, polynomial, rev_in, rev_out) = configured();
    if rev_in > 1 {
        let before = crc;
        assert_eq!(crc.write8(0, byte), Err(RegisterError::Configuration));
        assert_eq!(crc, before);
    } else {
        let input = if rev_in == 0 {
            byte
        } else {
            byte.reverse_bits()
        };
        crc.write8(0, byte).unwrap();
        let expected = reference(u32::from(input), 8, width, polynomial, rev_out);
        assert_eq!(crc.read32(0), Ok(expected));
    }
}
