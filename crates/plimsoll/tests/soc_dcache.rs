//! PM0253 Rev 6 §§4.5–4.6, 4.8–4.9.3. DS13313 Rev 5 §3.1.
#![forbid(unsafe_code)]

use plimsoll::stm32h723::{
    CachePolicy, CacheStats, DataCache, DmaController, DmaMemory, Mpu, RegisterError, SystemBlock,
    policy_for,
};

const AXI: u32 = 0x2400_0000;
const SAME_SET: u32 = 0x2000;
const RX_REQUEST: u8 = 45;
const TX_REQUEST: u8 = 46;
const RX_REG: u32 = 0x4000_4824;
const TX_REG: u32 = 0x4000_4828;

struct Ram {
    base: u32,
    bytes: Vec<u8>,
    blocked_write: Option<u32>,
}

impl Ram {
    fn new(base: u32, len: usize, fill: u8) -> Self {
        Self {
            base,
            bytes: vec![fill; len],
            blocked_write: None,
        }
    }

    fn span(&self, addr: u32, len: usize) -> Option<core::ops::Range<usize>> {
        if !matches!(len, 1 | 2) || len == 2 && addr & 1 != 0 {
            return None;
        }
        let start = addr.checked_sub(self.base)? as usize;
        let end = start.checked_add(len)?;
        (end <= self.bytes.len()).then_some(start..end)
    }
}

impl DmaMemory for Ram {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        let Some(span) = self.span(addr, dst.len()) else {
            return false;
        };
        dst.copy_from_slice(&self.bytes[span]);
        true
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> bool {
        let Some(span) = self.span(addr, src.len()) else {
            return false;
        };
        if self
            .blocked_write
            .is_some_and(|blocked| blocked >= addr && blocked - addr < src.len() as u32)
        {
            return false;
        }
        self.bytes[span].copy_from_slice(src);
        true
    }
}

fn cpu_byte(cache: &mut DataCache, addr: u32, mpu: &Mpu, mem: &mut Ram) -> u8 {
    let mut byte = [0];
    assert!(cache.cpu_read(addr, &mut byte, mpu, true, mem));
    byte[0]
}

fn mpu_region(base: u32, attributes: u32) -> Mpu {
    let mut system = SystemBlock::default();
    system.write32(0xe000_ed9c, base | 0x10).unwrap();
    // Full access and a 32-byte region. Outside the region, allow the privileged background map.
    system
        .write32(0xe000_eda0, 0x0300_0009 | attributes)
        .unwrap();
    system.write32(0xe000_ed94, 5).unwrap();
    system.mpu
}

fn dma_stream(
    request: u8,
    peripheral: u32,
    buffer: u32,
    count: u32,
    control: u32,
) -> DmaController {
    let mut dma = DmaController::default();
    for (address, value) in [
        (0x4002_0800, u32::from(request)),
        (0x4002_0014, count),
        (0x4002_0018, peripheral),
        (0x4002_001c, buffer),
        (0x4002_0010, 0x10_0000 | control),
    ] {
        dma.write32(address, value).unwrap();
    }
    dma
}

#[test]
fn dma_rx_remains_stale_until_the_cpu_invalidates_the_line() {
    let mut cache = DataCache::new();
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 32, 0x19);
    let addr = AXI + 7;
    assert_eq!(cpu_byte(&mut cache, addr, &mpu, &mut mem), 0x19);
    let mut dma = dma_stream(RX_REQUEST, RX_REG, addr, 1, 1);
    assert_eq!(dma.receive(RX_REQUEST, RX_REG, 1, 0xf1, &mut mem), Ok(true));
    assert_eq!(mem.bytes[7], 0xf1);
    assert_eq!(cpu_byte(&mut cache, addr, &mpu, &mut mem), 0x19);
    assert_eq!(cache.maintain(0xe000_ef5c, AXI + 31, &mut mem), Ok(true));
    assert_eq!(cpu_byte(&mut cache, addr, &mpu, &mut mem), 0xf1);
}

#[test]
fn dma_tx_reads_backing_memory_until_the_cpu_cleans_the_line() {
    let mut cache = DataCache::new();
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 32, 0x12);
    let addr = AXI + 4;
    assert!(cache.cpu_write(addr, &[0x57, 0xab], &mpu, true, &mut mem));
    // Two byte requests at the same address (MINC clear).
    let mut dma = dma_stream(TX_REQUEST, TX_REG, addr, 2, 0x41);
    assert_eq!(
        dma.transmit(TX_REQUEST, TX_REG, 1, &mut mem),
        Ok(Some(0x12))
    );
    assert_eq!(cache.maintain(0xe000_ef68, addr + 1, &mut mem), Ok(true));
    assert_eq!(
        dma.transmit(TX_REQUEST, TX_REG, 1, &mut mem),
        Ok(Some(0x57))
    );
    assert_eq!(mem.bytes[4..6], [0x57, 0xab]);
    let fills = cache.stats().fills;
    assert_eq!(cpu_byte(&mut cache, addr, &mpu, &mut mem), 0x57);
    assert_eq!(cache.stats().fills, fills);
}

#[test]
fn false_sharing_makes_eviction_clobber_dma_rx_or_invalidation_drop_the_cpu_store() {
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 5 * SAME_SET as usize, 0x11);
    for invalidate in [false, true] {
        mem.bytes.fill(0x11);
        let mut cache = DataCache::new();
        assert!(cache.cpu_write(AXI + 7, &[0xa5], &mpu, true, &mut mem));
        let mut dma = dma_stream(RX_REQUEST, RX_REG, AXI + 8, 1, 1);
        assert_eq!(dma.receive(RX_REQUEST, RX_REG, 1, 0xe3, &mut mem), Ok(true));
        if invalidate {
            assert_eq!(cache.maintain(0xe000_ef5c, AXI + 8, &mut mem), Ok(true));
        }
        for bank in 1..=4 {
            cpu_byte(&mut cache, AXI + bank * SAME_SET, &mpu, &mut mem);
        }
        let expected = if invalidate {
            [0x11, 0xe3]
        } else {
            [0xa5, 0x11]
        };
        assert_eq!(mem.bytes[7..9], expected);
        assert_eq!(cache.stats().writebacks, u64::from(!invalidate));
        assert_eq!(cache.stats().invalidations, u64::from(invalidate));
    }
}

#[test]
fn non_cacheable_and_tcm_accesses_observe_backing_memory_updates() {
    // TCM bypasses even when the MPU describes it as write-back, write-allocate.
    for (base, attributes) in [(AXI, 0x0008_0000), (0x2000_0000, 0x000b_0000)] {
        let mpu = mpu_region(base, attributes);
        let mut cache = DataCache::new();
        let mut mem = Ram::new(base, 32, 0x12);
        assert_eq!(cpu_byte(&mut cache, base, &mpu, &mut mem), 0x12);
        assert!(mem.write(base, &[0x24]));
        assert_eq!(cpu_byte(&mut cache, base, &mpu, &mut mem), 0x24);
        assert!(cache.cpu_write(base, &[0x5f], &mpu, true, &mut mem));
        assert_eq!(mem.bytes[0], 0x5f);
        assert_eq!(cache.stats(), CacheStats::default());
    }
}

#[test]
fn write_through_stores_are_visible_to_dma_on_hits_and_misses() {
    let mut cache = DataCache::new();
    let mpu = mpu_region(AXI, 0x0002_0000);
    let mut mem = Ram::new(AXI, 32, 0x12);
    let addr = AXI + 1;
    let mut dma = dma_stream(TX_REQUEST, TX_REG, addr, 2, 0x41);
    assert!(cache.cpu_write(addr, &[0x31], &mpu, true, &mut mem));
    assert_eq!(cache.stats().fills, 0);
    assert_eq!(
        dma.transmit(TX_REQUEST, TX_REG, 1, &mut mem),
        Ok(Some(0x31))
    );
    assert_eq!(cpu_byte(&mut cache, addr, &mpu, &mut mem), 0x31);
    assert!(cache.cpu_write(addr, &[0x32], &mpu, true, &mut mem));
    assert_eq!(
        dma.transmit(TX_REQUEST, TX_REG, 1, &mut mem),
        Ok(Some(0x32))
    );
    assert_eq!(cpu_byte(&mut cache, addr, &mpu, &mut mem), 0x32);
    assert_eq!(cache.maintain(0xe000_ef68, addr, &mut mem), Ok(true));
    assert_eq!(cache.stats().writebacks, 0);
}

#[test]
fn policies_follow_the_inner_mpu_attributes_and_default_map() {
    use CachePolicy::{Bypass, WriteBackNoWriteAlloc, WriteBackWriteAlloc, WriteThrough};
    for (attr, policy) in [
        (0x0000_0000, Bypass),
        (0x0001_0000, Bypass),
        (0x0002_0000, WriteThrough),
        (0x0003_0000, WriteBackNoWriteAlloc),
        (0x0007_0000, Bypass),
        (0x0008_0000, Bypass),
        (0x000b_0000, WriteBackWriteAlloc),
        (0x0010_0000, Bypass),
        (0x0038_0000, Bypass),
        (0x0039_0000, WriteBackWriteAlloc),
        (0x003a_0000, WriteThrough),
        (0x003b_0000, WriteBackNoWriteAlloc),
    ] {
        let mpu = mpu_region(AXI, attr);
        assert_eq!(policy_for(&mpu, AXI + 31), policy, "attributes {attr:#x}");
        assert_eq!(policy_for(&mpu, AXI + 32), WriteBackWriteAlloc);
    }
    let mpu = Mpu::default();
    for (addr, policy) in [
        (0x0000_ffff, Bypass),
        (0x0001_0000, WriteThrough),
        (0x1fff_ffff, WriteThrough),
        (0x2000_0000, Bypass),
        (0x2001_ffff, Bypass),
        (0x2002_0000, WriteBackWriteAlloc),
        (0x3fff_ffff, WriteBackWriteAlloc),
        (0x4000_0000, Bypass),
        (0x6000_0000, Bypass),
    ] {
        assert_eq!(policy_for(&mpu, addr), policy, "address {addr:#x}");
    }
    let mpu = mpu_region(0x4000_0000, 0x000b_0000);
    assert_eq!(policy_for(&mpu, 0x4000_0000), Bypass);
}

#[test]
fn write_back_without_write_allocate_only_defers_stores_to_resident_lines() {
    let mut cache = DataCache::new();
    let mpu = mpu_region(AXI, 0x0003_0000);
    let mut mem = Ram::new(AXI, 32, 0);
    assert!(cache.cpu_write(AXI, &[1], &mpu, true, &mut mem));
    assert_eq!(mem.bytes[0], 1);
    assert_eq!(cache.stats().fills, 0);
    assert_eq!(cpu_byte(&mut cache, AXI, &mpu, &mut mem), 1);
    assert!(cache.cpu_write(AXI, &[2], &mpu, true, &mut mem));
    assert_eq!(mem.bytes[0], 1);
    assert_eq!(cache.maintain(0xe000_ef68, AXI, &mut mem), Ok(true));
    assert_eq!(mem.bytes[0], 2);
}

#[test]
fn a_fifth_conflicting_line_evicts_and_writes_back_the_least_recently_used_way() {
    let mut cache = DataCache::new();
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 5 * SAME_SET as usize, 0);
    for bank in 0..4 {
        assert!(cache.cpu_write(
            AXI + bank * SAME_SET + 5,
            &[bank as u8 + 1],
            &mpu,
            true,
            &mut mem
        ));
    }
    assert_eq!(cpu_byte(&mut cache, AXI + 5, &mpu, &mut mem), 1);
    assert_eq!(
        cpu_byte(&mut cache, AXI + 4 * SAME_SET + 5, &mpu, &mut mem),
        0
    );
    assert_eq!(mem.bytes[5], 0);
    assert_eq!(mem.bytes[SAME_SET as usize + 5], 2);
    assert_eq!(
        cache.stats(),
        CacheStats {
            hits: 1,
            misses: 5,
            fills: 5,
            writebacks: 1,
            evictions: 1,
            ..CacheStats::default()
        }
    );
}

#[test]
fn poisoned_reset_reads_are_reproducible_and_a_full_sweep_discards_the_poison() {
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 32 * SAME_SET as usize, 0x12);
    let mut cache = DataCache::new_poisoned(39);
    let poison = cpu_byte(&mut cache, AXI, &mpu, &mut mem);
    assert_ne!(poison, 0x12);
    assert_eq!(cache.stats().hits, 1);
    assert_eq!(
        cpu_byte(&mut DataCache::new_poisoned(39), AXI, &mpu, &mut mem),
        poison
    );

    let mut uncached = [0];
    assert!(cache.cpu_read(AXI, &mut uncached, &mpu, false, &mut mem));
    assert_eq!(uncached, [0x12]);
    for way in 0..4 {
        for set in 0..256 {
            assert_eq!(
                cache.maintain(0xe000_ef60, way << 30 | set << 5, &mut mem),
                Ok(true)
            );
        }
    }
    assert_eq!(cache.stats().writebacks, 0);
    for bank in 0..32 {
        for set in 0..256 {
            assert_eq!(
                cpu_byte(&mut cache, AXI + bank * SAME_SET + set * 32, &mpu, &mut mem),
                0x12
            );
        }
    }
    assert_eq!(cache.stats().hits, 1);
    assert_eq!(cache.stats().writebacks, 0);
}

#[test]
fn replacing_a_poisoned_line_can_write_garbage_over_backing_memory() {
    let mpu = Mpu::default();
    let mut cache = DataCache::new_poisoned(39);
    let mut mem = Ram::new(AXI, 40 * SAME_SET as usize, 0);
    for bank in 32..36 {
        assert_eq!(
            cpu_byte(&mut cache, AXI + bank * SAME_SET, &mpu, &mut mem),
            0
        );
    }
    assert_ne!(mem.bytes[0], 0);
    assert!(cache.stats().writebacks > 0);
}

#[test]
fn unaligned_reads_and_writes_split_at_a_line_boundary() {
    let mut cache = DataCache::new();
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 64, 0);
    for (i, byte) in mem.bytes.iter_mut().enumerate() {
        *byte = i as u8;
    }
    let mut value = [0; 4];
    assert!(cache.cpu_read(AXI + 29, &mut value, &mpu, true, &mut mem));
    assert_eq!(value, [29, 30, 31, 32]);
    assert!(cache.cpu_write(AXI + 31, &[0xa1, 0xb2, 0xc3], &mpu, true, &mut mem));
    assert_eq!(mem.bytes[30..35], [30, 31, 32, 33, 34]);
    assert!(cache.cpu_read(AXI + 30, &mut value, &mpu, true, &mut mem));
    assert_eq!(value, [30, 0xa1, 0xb2, 0xc3]);
    assert_eq!(cache.maintain(0xe000_ef70, AXI + 31, &mut mem), Ok(true));
    assert_eq!(mem.bytes[30..35], [30, 0xa1, 32, 33, 34]);
    assert_eq!(cache.maintain(0xe000_ef70, AXI + 32, &mut mem), Ok(true));
    assert_eq!(mem.bytes[30..35], [30, 0xa1, 0xb2, 0xc3, 34]);
    assert_eq!(cache.stats().invalidations, 2);
}

#[test]
fn set_way_clean_preserves_a_line_and_clean_invalidate_removes_it() {
    let mut cache = DataCache::new();
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 2 * SAME_SET as usize, 0);
    let first = AXI + 0x1fe3;
    let second = first + SAME_SET;
    assert!(cache.cpu_write(first, &[4], &mpu, true, &mut mem));
    assert!(cache.cpu_write(second, &[9], &mpu, true, &mut mem));
    assert_eq!(cache.maintain(0xe000_ef6c, 0x4000_1fe0, &mut mem), Ok(true));
    assert_eq!(mem.bytes[0x3fe3], 9);
    assert_eq!(mem.bytes[0x1fe3], 0);
    assert!(mem.write(second, &[10]));
    assert_eq!(cpu_byte(&mut cache, second, &mpu, &mut mem), 9);
    assert_eq!(cache.maintain(0xe000_ef74, 0x0000_1fe0, &mut mem), Ok(true));
    assert_eq!(mem.bytes[0x1fe3], 4);
    assert!(mem.write(first, &[5]));
    assert_eq!(cpu_byte(&mut cache, first, &mpu, &mut mem), 5);
    assert_eq!(
        cache.maintain(0xe000_ef64, first, &mut mem),
        Err(RegisterError::Access)
    );
}

#[test]
fn a_failed_writeback_retains_the_dirty_victim_for_retry() {
    let mut cache = DataCache::new();
    let mpu = Mpu::default();
    let mut mem = Ram::new(AXI, 5 * SAME_SET as usize, 0);
    for bank in 0..4 {
        assert!(cache.cpu_write(AXI + bank * SAME_SET, &[0x9a], &mpu, true, &mut mem));
    }

    mem.blocked_write = Some(AXI + 1);
    let mut dst = [0x33];
    let new_line = AXI + 4 * SAME_SET;
    assert!(!cache.cpu_read(new_line, &mut dst, &mpu, true, &mut mem));
    assert_eq!(dst, [0x33]);
    assert_eq!(cache.stats().evictions, 0);
    assert_eq!(cache.maintain(0xe000_ef70, AXI, &mut mem), Ok(false));
    assert_eq!(cache.stats().invalidations, 0);
    assert_eq!(cache.stats().writebacks, 0);

    mem.blocked_write = None;
    assert!(cache.cpu_read(new_line, &mut dst, &mpu, true, &mut mem));
    assert_eq!(dst, [0]);
    assert_eq!(mem.bytes[0], 0x9a);
    assert_eq!(cache.stats().evictions, 1);
    assert_eq!(cache.stats().writebacks, 1);
}

#[test]
fn failed_write_through_stores_leave_the_completed_prefix_coherent() {
    let mut cache = DataCache::new();
    let mpu = mpu_region(AXI, 0x0002_0000);
    let mut mem = Ram::new(AXI, 32, 0);
    assert_eq!(cpu_byte(&mut cache, AXI, &mpu, &mut mem), 0);
    mem.blocked_write = Some(AXI + 2);
    assert!(!cache.cpu_write(AXI, &[1, 2, 3, 4], &mpu, true, &mut mem));
    let mut dst = [0; 4];
    assert!(cache.cpu_read(AXI, &mut dst, &mpu, true, &mut mem));
    assert_eq!(dst, [1, 2, 0, 0]);
    assert_eq!(mem.bytes[..4], dst);
}

#[test]
fn accesses_past_the_end_of_the_address_space_fail_before_transferring_bytes() {
    let mut cache = DataCache::new();
    let mpu = Mpu::default();
    let mut mem = Ram::new(u32::MAX, 1, 0x44);
    let mut dst = [0x22; 2];
    assert!(!cache.cpu_read(u32::MAX, &mut dst, &mpu, true, &mut mem));
    assert!(!cache.cpu_write(u32::MAX, &[0x55, 0x66], &mpu, true, &mut mem));
    assert_eq!(dst, [0x22; 2]);
    assert_eq!(cpu_byte(&mut cache, u32::MAX, &mpu, &mut mem), 0x44);
    assert!(cache.cpu_read(u32::MAX, &mut [], &mpu, true, &mut mem));
}
