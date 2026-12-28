//! PM0253 Rev 6 §§4.5.3 and 4.8.2–4.8.3. Data cache maintenance and dirty replacement.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/stm32h723/soc/dcache.rs"]
pub mod dcache;
#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use dcache::{CacheMemory, CacheStats, Set, set_index, set_way};
use plimsoll::stm32h723::{DmaMemory, Mpu, RegisterError};

const LINE: u32 = 0x2400_1fe0;
const WAY_STRIDE: u32 = 8192;

struct Memory {
    bytes: [u8; 32],
    writes: usize,
    replacement: Option<u32>,
}

impl CacheMemory for Memory {
    fn read_line(&mut self, addr: u32, dst: &mut [u8; 32]) -> bool {
        if self.replacement == Some(addr) {
            assert_eq!(self.writes, 1, "the victim must be written before refill");
            self.replacement = None;
        }
        *dst = if addr == LINE { self.bytes } else { [0; 32] };
        true
    }

    fn write_line(&mut self, addr: u32, src: &[u8; 32]) -> bool {
        if addr != LINE {
            return false;
        }
        self.bytes = *src;
        self.writes += 1;
        true
    }

    fn read_uncached(&mut self, _: u32, _: &mut [u8]) -> bool {
        panic!("all reads in this proof are cacheable");
    }

    fn write_uncached(&mut self, _: u32, _: &[u8]) -> bool {
        panic!("all writes in this proof are write-back and write-allocate");
    }
}

#[kani::proof]
fn set_and_way_match_the_register_fields_for_every_operand() {
    let operand: u32 = kani::any();
    let way_width = u32::MAX / 4 + 1;
    let expected_way = operand / way_width;
    let expected_set = operand / 32 % 256;
    assert_eq!(
        set_way(operand),
        (expected_set as usize, expected_way as usize)
    );
}

#[kani::proof]
#[kani::unwind(6)]
fn a_dirty_victim_is_written_in_full_before_a_conflicting_refill() {
    let data: [u8; 32] = kani::any();
    let initial: [u8; 32] = kani::any();
    let mut mem = Memory {
        bytes: initial,
        writes: 0,
        replacement: Some(LINE + 4 * WAY_STRIDE),
    };
    let mut set = Set::RESET;
    let mut stats = CacheStats::default();

    let way = set.fill(LINE, &mut mem, &mut stats).unwrap();
    assert!(set.write(way, LINE, &data, false, &mut mem));
    for bank in 1..=4 {
        let way = set
            .fill(LINE + bank * WAY_STRIDE, &mut mem, &mut stats)
            .unwrap();
        set.read(way, 0, &mut [0; 1]);
    }
    let byte = usize::from(kani::any::<u8>() & 31);
    assert_eq!(mem.bytes[byte], data[byte]);
    assert_eq!(mem.replacement, None);
    assert_eq!(stats.evictions, 1);
    assert_eq!(stats.writebacks, 1);
}

#[kani::proof]
#[kani::unwind(6)]
fn address_maintenance_preserves_other_ways_in_the_selected_set() {
    let operand_offset = u32::from(kani::any::<u8>() & 31);
    let target: u8 = kani::any();
    let other: u8 = kani::any();
    let clean: bool = kani::any();
    let other_addr = LINE + WAY_STRIDE;
    let mut mem = Memory {
        bytes: [0x12; 32],
        writes: 0,
        replacement: None,
    };
    let mut set = Set::RESET;
    let mut stats = CacheStats::default();

    let way = set.fill(LINE, &mut mem, &mut stats).unwrap();
    assert!(set.write(way, LINE + 17, &[target], false, &mut mem));
    let other_way = set.fill(other_addr, &mut mem, &mut stats).unwrap();
    assert!(set.write(other_way, other_addr + 5, &[other], false, &mut mem));

    let operand = LINE | operand_offset;
    assert_eq!(set_index(operand), set_index(other_addr));
    if clean {
        assert!(set.clean_matching(operand, false, &mut mem, &mut stats));
    } else {
        set.invalidate_matching(operand, &mut stats);
    }

    let mut expected = [0x12; 32];
    if clean {
        expected[17] = target;
    }
    let byte = usize::from(kani::any::<u8>() & 31);
    assert_eq!(mem.bytes[byte], expected[byte]);
    assert_eq!(mem.writes, usize::from(clean));
    assert_eq!(set.lookup(LINE), clean.then_some(way));

    assert_eq!(set.lookup(other_addr), Some(other_way));
    let mut actual = [0];
    set.read(other_way, 5, &mut actual);
    assert_eq!(actual, [other]);
    // This fixture rejects writeback at other_addr. The other way is still dirty.
    assert!(!set.clean_matching(other_addr, false, &mut mem, &mut stats));
}
