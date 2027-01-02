//! PM0253 Rev 6 §§4.5.3 and 4.8.2–4.8.3. Data cache maintenance and dirty replacement.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/stm32h723/soc/dcache.rs"]
pub mod dcache;
#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use dcache::{
    CacheBank, CacheMemory, CachePolicy, CacheStats, Set, policy_for, set_index, set_way,
};
use plimsoll::stm32h723::{DmaMemory, Mpu, RegisterError, SystemBlock};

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

const AXI: u32 = 0x2400_0000;

struct TwoLineRam {
    base: u32,
    bytes: [u8; 64],
}

impl CacheMemory for TwoLineRam {
    fn read_line(&mut self, addr: u32, dst: &mut [u8; 32]) -> bool {
        let Some(off) = addr.checked_sub(self.base) else {
            return false;
        };
        let start = off as usize;
        if start + 32 > self.bytes.len() {
            return false;
        }
        dst.copy_from_slice(&self.bytes[start..start + 32]);
        true
    }

    fn write_line(&mut self, addr: u32, src: &[u8; 32]) -> bool {
        let Some(off) = addr.checked_sub(self.base) else {
            return false;
        };
        let start = off as usize;
        if start + 32 > self.bytes.len() {
            return false;
        }
        self.bytes[start..start + 32].copy_from_slice(src);
        true
    }

    fn read_uncached(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        let Some(off) = addr.checked_sub(self.base) else {
            return false;
        };
        let start = off as usize;
        let Some(end) = start.checked_add(dst.len()) else {
            return false;
        };
        if end > self.bytes.len() {
            return false;
        }
        dst.copy_from_slice(&self.bytes[start..end]);
        true
    }

    fn write_uncached(&mut self, addr: u32, src: &[u8]) -> bool {
        let Some(off) = addr.checked_sub(self.base) else {
            return false;
        };
        let start = off as usize;
        let Some(end) = start.checked_add(src.len()) else {
            return false;
        };
        if end > self.bytes.len() {
            return false;
        }
        self.bytes[start..end].copy_from_slice(src);
        true
    }
}

struct TwoWayMem {
    line0: u32,
    line1: u32,
    buf0: [u8; 32],
    buf1: [u8; 32],
    block_line0_write: bool,
}

impl CacheMemory for TwoWayMem {
    fn read_line(&mut self, addr: u32, dst: &mut [u8; 32]) -> bool {
        if addr == self.line0 {
            *dst = self.buf0;
            true
        } else if addr == self.line1 {
            *dst = self.buf1;
            true
        } else {
            false
        }
    }

    fn write_line(&mut self, addr: u32, src: &[u8; 32]) -> bool {
        if addr == self.line0 {
            if self.block_line0_write {
                return false;
            }
            self.buf0 = *src;
            true
        } else if addr == self.line1 {
            self.buf1 = *src;
            true
        } else {
            false
        }
    }

    fn read_uncached(&mut self, _: u32, _: &mut [u8]) -> bool {
        false
    }

    fn write_uncached(&mut self, _: u32, _: &[u8]) -> bool {
        false
    }
}

fn mpu_with_region(base: u32, size_field: u32, attrs: u32) -> Mpu {
    let mut system = SystemBlock::default();
    system.write32(0xe000_ed9c, base | 0x10).unwrap();
    system
        .write32(0xe000_eda0, 0x0300_0001 | (size_field << 1) | attrs)
        .unwrap();
    system.write32(0xe000_ed94, 5).unwrap();
    system.mpu
}

#[kani::proof]
#[kani::unwind(17)]
fn mpu_policy_composition_agrees_with_pm0253_for_every_address_and_attribute() {
    let addr: u32 = kani::any();
    let tex = u32::from(kani::any::<u8>() & 7);
    let cb = u32::from(kani::any::<u8>() & 3);
    let shareable: bool = kani::any();
    let enabled: bool = kani::any();

    let mut system = SystemBlock::default();
    let attrs = (tex << 19) | (u32::from(shareable) << 18) | (cb << 16);
    // 64 KiB region at AXI SRAM (SIZE = 15, full access AP = 3).
    let rasr = 0x0300_001f | attrs;
    let valid_encoding = !matches!((tex, cb), (1, 1 | 2) | (2, 1..=3) | (3, _));
    system.write32(0xe000_ed9c, AXI | 0x10).unwrap();
    let res = system.write32(0xe000_eda0, rasr);
    if !valid_encoding {
        assert_eq!(res, Err(RegisterError::Configuration));
        return;
    }
    res.unwrap();
    if enabled {
        system.write32(0xe000_ed94, 5).unwrap();
    }

    let expected = if matches!(addr, 0..=0xffff | 0x2000_0000..=0x2001_ffff | 0x4000_0000..) {
        CachePolicy::Bypass
    } else if enabled && (AXI..AXI + 0x10000).contains(&addr) {
        if shareable {
            CachePolicy::Bypass
        } else {
            match (tex, cb) {
                (0 | 4..=7, 2) => CachePolicy::WriteThrough,
                (0 | 4..=7, 3) => CachePolicy::WriteBackNoWriteAlloc,
                (1, 3) | (4..=7, 1) => CachePolicy::WriteBackWriteAlloc,
                _ => CachePolicy::Bypass,
            }
        }
    } else if addr < 0x2000_0000 {
        CachePolicy::WriteThrough
    } else {
        CachePolicy::WriteBackWriteAlloc
    };
    assert_eq!(policy_for(&system.mpu, addr), expected);
}

#[inline(always)]
fn check_cache_policy(mode: u8) {
    let offset = 5_u32;
    let init: u8 = kani::any();
    let v0: u8 = kani::any();
    let v1: u8 = kani::any();
    let dma_val: u8 = kani::any();

    let attrs = match mode {
        0 => 0x0008_0000, // Normal Non-Cacheable (Bypass)
        1 => 0x0002_0000, // Write-Through, no write-allocate
        2 => 0x0003_0000, // Write-Back, no write-allocate
        _ => 0x000b_0000, // Write-Back, write-allocate
    };
    let mpu = mpu_with_region(AXI, 4, attrs);
    let mut cache = CacheBank::<1>::new();
    let mut mem = TwoLineRam {
        base: AXI,
        bytes: [init; 64],
    };
    let addr = AXI + offset;
    let idx = offset as usize;
    let mut byte = [0];

    // Step 1: cold CPU store.
    assert!(cache.cpu_write(addr, &[v0], &mpu, true, &mut mem));
    match mode {
        0 => {
            assert_eq!(mem.bytes[idx], v0);
            assert_eq!(cache.stats(), CacheStats::default());
            mem.bytes[idx] = dma_val;
            assert!(cache.cpu_read(addr, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [dma_val]);
            assert_eq!(cache.stats(), CacheStats::default());
        }
        1 => {
            assert_eq!(mem.bytes[idx], v0);
            assert_eq!(cache.stats().fills, 0);
            assert_eq!(cache.stats().misses, 1);
            assert!(cache.cpu_read(addr, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [v0]);
            assert_eq!(cache.stats().fills, 1);
            assert!(cache.cpu_write(addr, &[v1], &mpu, true, &mut mem));
            assert_eq!(mem.bytes[idx], v1);
            assert_eq!(cache.stats().hits, 1);
            assert!(cache.cpu_read(addr, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [v1]);
            assert_eq!(cache.maintain(0xe000_ef68, addr, &mut mem), Ok(true));
            assert_eq!(cache.stats().writebacks, 0);
        }
        2 => {
            assert_eq!(mem.bytes[idx], v0);
            assert_eq!(cache.stats().fills, 0);
            assert!(cache.cpu_read(addr, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [v0]);
            assert_eq!(cache.stats().fills, 1);
            assert!(cache.cpu_write(addr, &[v1], &mpu, true, &mut mem));
            assert_eq!(mem.bytes[idx], v0);
            assert!(cache.cpu_read(addr, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [v1]);
            assert_eq!(cache.maintain(0xe000_ef68, addr, &mut mem), Ok(true));
            assert_eq!(mem.bytes[idx], v1);
            assert_eq!(cache.stats().writebacks, 1);
        }
        _ => {
            assert_eq!(mem.bytes[idx], init);
            assert_eq!(cache.stats().fills, 1);
            assert!(cache.cpu_read(addr, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [v0]);
            assert!(cache.cpu_write(addr, &[v1], &mpu, true, &mut mem));
            assert_eq!(mem.bytes[idx], init);
            assert_eq!(cache.maintain(0xe000_ef68, addr, &mut mem), Ok(true));
            assert_eq!(mem.bytes[idx], v1);
            assert_eq!(cache.stats().writebacks, 1);
        }
    }
}

#[kani::proof]
#[kani::unwind(17)]
fn cache_policies_enforce_bypass_write_through_and_write_back_allocation_rules() {
    check_cache_policy(0);
    check_cache_policy(1);
    check_cache_policy(2);
    check_cache_policy(3);
}

#[inline(always)]
fn check_straddle(offset: u32, len: usize) {
    let init: [u8; 6] = kani::any();
    let new_data: [u8; 4] = kani::any();

    let mut mem = TwoLineRam {
        base: AXI,
        bytes: [0x5a; 64],
    };
    mem.bytes[29..35].copy_from_slice(&init);
    let expected_old = mem.bytes;

    let mpu = Mpu::default();
    let mut cache = CacheBank::<2>::new();
    let addr = AXI + offset;
    let start = offset as usize;

    let mut read_buf = [0; 4];
    assert!(cache.cpu_read(addr, &mut read_buf[..len], &mpu, true, &mut mem));
    assert_eq!(read_buf[..len], expected_old[start..start + len]);
    assert_eq!(cache.stats().fills, 2);

    assert!(cache.cpu_write(addr, &new_data[..len], &mpu, true, &mut mem));
    assert_eq!(mem.bytes[29..35], expected_old[29..35]);

    assert!(cache.cpu_read(addr, &mut read_buf[..len], &mpu, true, &mut mem));
    assert_eq!(read_buf[..len], new_data[..len]);
    assert_eq!(cache.stats().fills, 2);

    let prefix = 32 - start;
    assert_eq!(cache.maintain(0xe000_ef70, AXI + 31, &mut mem), Ok(true));
    assert_eq!(mem.bytes[start..32], new_data[..prefix]);
    assert_eq!(mem.bytes[32..start + len], expected_old[32..start + len]);
    assert_eq!(cache.stats().writebacks, 1);
    assert_eq!(cache.stats().invalidations, 1);

    assert_eq!(cache.maintain(0xe000_ef70, AXI + 32, &mut mem), Ok(true));
    assert_eq!(mem.bytes[start..start + len], new_data[..len]);
    assert_eq!(cache.stats().writebacks, 2);
    assert_eq!(cache.stats().invalidations, 2);
}

#[kani::proof]
#[kani::unwind(17)]
fn unaligned_16_and_32_bit_accesses_straddling_line_boundary_stay_coherent() {
    check_straddle(31, 2);
    check_straddle(29, 4);
    check_straddle(30, 4);
    check_straddle(31, 4);
}

#[inline(always)]
fn check_maintenance_op(op: u8) {
    let dirty: bool = kani::any();
    let v0: u8 = kani::any();
    let v1: u8 = kani::any();
    let other_init: u8 = kani::any();
    let other_val: u8 = kani::any();
    let external_val: u8 = kani::any();

    let line0 = LINE;
    let line1 = line0 + WAY_STRIDE;
    let mut mem = TwoWayMem {
        line0,
        line1,
        buf0: [v0; 32],
        buf1: [other_init; 32],
        block_line0_write: false,
    };
    let mpu = Mpu::default();
    let mut cache = CacheBank::<1>::new();
    let mut byte = [0];

    assert!(cache.cpu_read(line0 + 3, &mut byte, &mpu, true, &mut mem));
    assert_eq!(byte, [v0]);
    if dirty {
        assert!(cache.cpu_write(line0 + 3, &[v1], &mpu, true, &mut mem));
    }
    assert!(cache.cpu_write(line1 + 7, &[other_val], &mpu, true, &mut mem));

    let sw_operand = 255_u32 << 5; // way 0, set 255
    let expected_val = if dirty { v1 } else { v0 };
    assert_eq!(
        cache.maintain(0xe000_ef64, line0, &mut mem),
        Err(RegisterError::Access)
    );

    match op {
        0 => {
            assert_eq!(cache.maintain(0xe000_ef60, sw_operand, &mut mem), Ok(true));
            assert_eq!(mem.buf0[3], v0);
            assert_eq!(cache.stats().writebacks, 0);
            assert_eq!(cache.stats().invalidations, 1);
            let fills = cache.stats().fills;
            assert!(cache.cpu_read(line0 + 3, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [v0]);
            assert_eq!(cache.stats().fills, fills + 1);
        }
        1 => {
            assert_eq!(cache.maintain(0xe000_ef6c, sw_operand, &mut mem), Ok(true));
            assert_eq!(mem.buf0[3], expected_val);
            assert_eq!(cache.stats().writebacks, u64::from(dirty));
            assert_eq!(cache.stats().cleans, 1);
            assert_eq!(cache.stats().invalidations, 0);
            assert_eq!(cache.maintain(0xe000_ef6c, sw_operand, &mut mem), Ok(true));
            assert_eq!(cache.stats().writebacks, u64::from(dirty));
            mem.buf0[3] = external_val;
            let fills = cache.stats().fills;
            assert!(cache.cpu_read(line0 + 3, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [expected_val]);
            assert_eq!(cache.stats().fills, fills);
        }
        2 => {
            if dirty {
                mem.block_line0_write = true;
                assert_eq!(cache.maintain(0xe000_ef70, line0 | 13, &mut mem), Ok(false));
                assert_eq!(cache.stats().writebacks, 0);
                assert_eq!(cache.stats().invalidations, 0);
                mem.block_line0_write = false;
            }
            assert_eq!(cache.maintain(0xe000_ef70, line0 | 13, &mut mem), Ok(true));
            assert_eq!(mem.buf0[3], expected_val);
            assert_eq!(cache.stats().writebacks, u64::from(dirty));
            assert_eq!(cache.stats().cleans, 1);
            assert_eq!(cache.stats().invalidations, 1);
            mem.buf0[3] = external_val;
            let fills = cache.stats().fills;
            assert!(cache.cpu_read(line0 + 3, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [external_val]);
            assert_eq!(cache.stats().fills, fills + 1);
        }
        _ => {
            assert_eq!(cache.maintain(0xe000_ef74, sw_operand, &mut mem), Ok(true));
            assert_eq!(mem.buf0[3], expected_val);
            assert_eq!(cache.stats().writebacks, u64::from(dirty));
            assert_eq!(cache.stats().cleans, 1);
            assert_eq!(cache.stats().invalidations, 1);
            mem.buf0[3] = external_val;
            let fills = cache.stats().fills;
            assert!(cache.cpu_read(line0 + 3, &mut byte, &mpu, true, &mut mem));
            assert_eq!(byte, [external_val]);
            assert_eq!(cache.stats().fills, fills + 1);
        }
    }

    let fills = cache.stats().fills;
    assert!(cache.cpu_read(line1 + 7, &mut byte, &mpu, true, &mut mem));
    assert_eq!(byte, [other_val]);
    assert_eq!(cache.stats().fills, fills);
    assert_eq!(mem.buf1[7], other_init);
}

#[kani::proof]
#[kani::unwind(17)]
fn full_cache_maintenance_ops_preserve_clean_dirty_and_way_isolation_invariants() {
    check_maintenance_op(0);
    check_maintenance_op(1);
    check_maintenance_op(2);
    check_maintenance_op(3);
}
