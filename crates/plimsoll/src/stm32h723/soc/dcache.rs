//! STM32H723 L1 data cache. PM0253 Rev 6 §§4.5, 4.6.6, 4.8 and 4.9.3.
//! DS13313 Rev 5 §3.1 specifies the 32 KiB data cache.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use super::{DmaMemory, Mpu, RegisterError};

const LINE_BYTES: usize = 32;
const SETS: usize = 256;
const WAYS: usize = 4;

pub(super) fn set_index(addr: u32) -> usize {
    ((addr >> 5) & 0xff) as usize
}

pub(super) fn set_way(operand: u32) -> (usize, usize) {
    (set_index(operand), (operand >> 30) as usize)
}

fn fits_address_space(addr: u32, len: usize) -> bool {
    len as u64 <= u64::from(u32::MAX - addr) + 1
}

/// Effective L1 data cache policy for a CPU address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachePolicy {
    /// Access backing memory directly.
    Bypass,
    /// Allocate on reads. Stores reach backing memory immediately and update resident lines.
    WriteThrough,
    /// Allocate on reads. Stores to resident lines are deferred until writeback.
    WriteBackNoWriteAlloc,
    /// Allocate on reads and writes. Stores are deferred until writeback.
    WriteBackWriteAlloc,
}

/// Resolve the L1 policy for an address whose CPU access has already been authorized.
///
/// Applies the inner encoding from PM0253 Rev 6 Tables 91–92 and defaults for Code and SRAM
/// from Table 17. TCM and addresses at or above 0x4000_0000 bypass in this model. Shareable
/// regions use the reset value of CACR.SIWT. Unsupported attribute encodings bypass.
pub fn policy_for(mpu: &Mpu, addr: u32) -> CachePolicy {
    use CachePolicy::{Bypass, WriteBackNoWriteAlloc, WriteBackWriteAlloc, WriteThrough};

    if matches!(addr, 0..=0xffff | 0x2000_0000..=0x2001_ffff | 0x4000_0000..) {
        return Bypass;
    }
    let Some(region) = mpu.region(addr) else {
        return if addr < 0x2000_0000 {
            WriteThrough
        } else {
            WriteBackWriteAlloc
        };
    };
    if region.rasr & (1 << 18) != 0 {
        return Bypass;
    }
    match (region.rasr >> 19 & 7, region.rasr >> 16 & 3) {
        (0 | 4..=7, 2) => WriteThrough,
        (0 | 4..=7, 3) => WriteBackNoWriteAlloc,
        (1, 3) | (4..=7, 1) => WriteBackWriteAlloc,
        _ => Bypass,
    }
}

/// Backing memory for data cache operations.
///
/// Transferred bytes before a failure may be visible. The adapter for [DmaMemory] uses
/// one-byte beats because that interface only promises byte and halfword transfers.
pub trait CacheMemory {
    /// Fetch a full 32-byte line starting at its aligned address.
    fn read_line(&mut self, line_addr: u32, dst: &mut [u8; 32]) -> bool;
    /// Write back a full 32-byte line starting at its aligned address.
    fn write_line(&mut self, line_addr: u32, src: &[u8; 32]) -> bool;
    /// Fetch bytes directly from backing memory.
    fn read_uncached(&mut self, addr: u32, dst: &mut [u8]) -> bool;
    /// Store bytes directly to backing memory.
    fn write_uncached(&mut self, addr: u32, src: &[u8]) -> bool;
}

impl<M: DmaMemory> CacheMemory for M {
    fn read_line(&mut self, line_addr: u32, dst: &mut [u8; 32]) -> bool {
        self.read_uncached(line_addr, dst)
    }

    fn write_line(&mut self, line_addr: u32, src: &[u8; 32]) -> bool {
        self.write_uncached(line_addr, src)
    }

    fn read_uncached(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        fits_address_space(addr, dst.len())
            && dst
                .iter_mut()
                .enumerate()
                .all(|(offset, byte)| self.read(addr + offset as u32, core::slice::from_mut(byte)))
    }

    fn write_uncached(&mut self, addr: u32, src: &[u8]) -> bool {
        fits_address_space(addr, src.len())
            && src
                .iter()
                .enumerate()
                .all(|(offset, byte)| self.write(addr + offset as u32, core::slice::from_ref(byte)))
    }
}

/// Counts of cache activity since construction. Counters saturate at `u64::MAX`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    /// Cacheable CPU line lookups that found a valid matching tag.
    pub hits: u64,
    /// Cacheable CPU line lookups without a valid matching tag.
    pub misses: u64,
    /// Successful line fills.
    pub fills: u64,
    /// Successful full-line writebacks, including those caused by eviction.
    pub writebacks: u64,
    /// Valid lines replaced by a successful fill.
    pub evictions: u64,
    /// Valid lines discarded by explicit maintenance.
    pub invalidations: u64,
    /// Successful explicit clean operations on valid lines, including clean lines.
    pub cleans: u64,
}

#[derive(Clone, Copy, Debug)]
struct Line {
    valid: bool,
    dirty: bool,
    tag: u32,
    data: [u8; LINE_BYTES],
}

impl Line {
    const INVALID: Self = Self {
        valid: false,
        dirty: false,
        tag: 0,
        data: [0; LINE_BYTES],
    };
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Set {
    lines: [Line; WAYS],
    lru: [u8; WAYS],
}

impl Set {
    pub(super) const RESET: Self = Self {
        lines: [Line::INVALID; WAYS],
        lru: [3, 2, 1, 0],
    };

    pub(super) fn lookup(&self, addr: u32) -> Option<usize> {
        let tag = addr >> 13;
        self.lines
            .iter()
            .position(|line| line.valid && line.tag == tag)
    }

    fn victim(&self) -> usize {
        self.lru
            .iter()
            .rev()
            .map(|&way| usize::from(way))
            .find(|&way| !self.lines[way].valid)
            .unwrap_or(usize::from(self.lru[WAYS - 1]))
    }

    fn touch(&mut self, way: usize) {
        let way = way as u8;
        let position = self.lru.iter().position(|&entry| entry == way).unwrap();
        self.lru.copy_within(..position, 1);
        self.lru[0] = way;
    }

    pub(super) fn read(&mut self, way: usize, offset: usize, dst: &mut [u8]) {
        dst.copy_from_slice(&self.lines[way].data[offset..offset + dst.len()]);
        self.touch(way);
    }

    pub(super) fn write(
        &mut self,
        way: usize,
        addr: u32,
        src: &[u8],
        write_through: bool,
        mem: &mut impl CacheMemory,
    ) -> bool {
        let line = &mut self.lines[way];
        let offset = (addr & 31) as usize;
        let cached = &mut line.data[offset..offset + src.len()];
        if write_through {
            for (i, (&byte, cached_byte)) in src.iter().zip(cached).enumerate() {
                if !mem.write_uncached(addr + i as u32, core::slice::from_ref(&byte)) {
                    return false;
                }
                *cached_byte = byte;
            }
        } else {
            cached.copy_from_slice(src);
            line.dirty = true;
        }
        self.touch(way);
        true
    }

    pub(super) fn fill(
        &mut self,
        addr: u32,
        mem: &mut impl CacheMemory,
        stats: &mut CacheStats,
    ) -> Option<usize> {
        let way = self.victim();
        if !self.writeback(set_index(addr), way, mem, stats) {
            return None;
        }
        let mut data = [0; LINE_BYTES];
        if !mem.read_line(addr & !31, &mut data) {
            return None;
        }
        let line = &mut self.lines[way];
        if line.valid {
            stats.evictions = stats.evictions.saturating_add(1);
        }
        *line = Line {
            valid: true,
            dirty: false,
            tag: addr >> 13,
            data,
        };
        stats.fills = stats.fills.saturating_add(1);
        Some(way)
    }

    fn writeback(
        &mut self,
        set: usize,
        way: usize,
        mem: &mut impl CacheMemory,
        stats: &mut CacheStats,
    ) -> bool {
        let line = &mut self.lines[way];
        if line.valid && line.dirty {
            let addr = (line.tag << 13) | ((set as u32) << 5);
            if !mem.write_line(addr, &line.data) {
                return false;
            }
            line.dirty = false;
            stats.writebacks = stats.writebacks.saturating_add(1);
        }
        true
    }

    fn invalidate(&mut self, way: usize, stats: &mut CacheStats) {
        let line = &mut self.lines[way];
        if line.valid {
            *line = Line::INVALID;
            stats.invalidations = stats.invalidations.saturating_add(1);
        }
    }

    pub(super) fn invalidate_matching(&mut self, addr: u32, stats: &mut CacheStats) {
        if let Some(way) = self.lookup(addr) {
            self.invalidate(way, stats);
        }
    }

    pub(super) fn clean_matching(
        &mut self,
        addr: u32,
        invalidate: bool,
        mem: &mut impl CacheMemory,
        stats: &mut CacheStats,
    ) -> bool {
        self.lookup(addr)
            .is_none_or(|way| self.clean(set_index(addr), way, invalidate, mem, stats))
    }

    fn clean(
        &mut self,
        set: usize,
        way: usize,
        invalidate: bool,
        mem: &mut impl CacheMemory,
        stats: &mut CacheStats,
    ) -> bool {
        if !self.lines[way].valid {
            return true;
        }
        if !self.writeback(set, way, mem, stats) {
            return false;
        }
        stats.cleans = stats.cleans.saturating_add(1);
        if invalidate {
            self.invalidate(way, stats);
        }
        true
    }
}

/// Deterministic four-way cache with 32-byte lines and per-set LRU replacement.
#[derive(Clone, Debug)]
pub struct CacheBank<const N: usize> {
    sets: [Set; N],
    stats: CacheStats,
}

/// Deterministic 256-set, four-way L1 data cache (32 KiB) matching STM32H723 silicon.
pub type DataCache = CacheBank<SETS>;

impl<const N: usize> Default for CacheBank<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> CacheBank<N> {
    /// Construct a cache with all lines invalid and empty counters.
    pub fn new() -> Self {
        Self {
            sets: [Set::RESET; N],
            stats: CacheStats::default(),
        }
    }

    /// Construct a repeatable example of indeterminate state after reset.
    ///
    /// Way zero covers the first 8 KiB of AXI SRAM with valid, dirty lines and seeded
    /// payloads. Other ways have distinct seeded AXI SRAM tags and seeded valid and
    /// dirty bits. An invalidate-by-set/way sweep discards the poison without writeback.
    pub fn new_poisoned(mut seed: u32) -> Self {
        fn next(seed: &mut u32) -> u32 {
            *seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *seed
        }

        let mut cache = Self::new();
        let axi_sram_tag = 0x2400_0000 >> 13;
        for set in &mut cache.sets {
            for (way, line) in set.lines.iter_mut().enumerate() {
                let state = next(&mut seed);
                let bank = if way == 0 {
                    0
                } else {
                    way as u32 * 8 + (state >> 27 & 7)
                };
                let valid = way == 0 || state & (1 << 31) != 0;
                *line = Line {
                    valid,
                    dirty: valid && (way == 0 || state & (1 << 30) != 0),
                    tag: axi_sram_tag + bank,
                    data: core::array::from_fn(|_| (next(&mut seed) >> 24) as u8),
                };
                line.data[0] |= 0x80;
            }
        }
        cache
    }

    /// Return the current activity counters.
    pub fn stats(&self) -> CacheStats {
        self.stats
    }

    /// Read bytes from the CPU, splitting at every line boundary.
    ///
    /// Returns false on a backing memory failure or address wrap. Any earlier completed
    /// bytes and cache effects remain visible. The caller handles MPU permissions.
    pub fn cpu_read(
        &mut self,
        mut addr: u32,
        mut dst: &mut [u8],
        mpu: &Mpu,
        dcache_enabled: bool,
        mem: &mut impl CacheMemory,
    ) -> bool {
        if !fits_address_space(addr, dst.len()) {
            return false;
        }
        while !dst.is_empty() {
            let offset = (addr & 31) as usize;
            let len = dst.len().min(LINE_BYTES - offset);
            let (chunk, rest) = dst.split_at_mut(len);
            if !dcache_enabled || policy_for(mpu, addr) == CachePolicy::Bypass {
                if !mem.read_uncached(addr, chunk) {
                    return false;
                }
            } else {
                let set = set_index(addr) % N;
                let Some(way) = self
                    .lookup(set, addr)
                    .or_else(|| self.sets[set].fill(addr, mem, &mut self.stats))
                else {
                    return false;
                };
                self.sets[set].read(way, offset, chunk);
            }
            addr = addr.wrapping_add(len as u32);
            dst = rest;
        }
        true
    }

    /// Write bytes from the CPU, splitting at every line boundary.
    ///
    /// Returns false on a backing memory failure or address wrap. Any earlier completed
    /// bytes and cache effects remain visible. The caller handles MPU permissions.
    pub fn cpu_write(
        &mut self,
        mut addr: u32,
        mut src: &[u8],
        mpu: &Mpu,
        dcache_enabled: bool,
        mem: &mut impl CacheMemory,
    ) -> bool {
        if !fits_address_space(addr, src.len()) {
            return false;
        }
        while !src.is_empty() {
            let offset = (addr & 31) as usize;
            let len = src.len().min(LINE_BYTES - offset);
            let (chunk, rest) = src.split_at(len);
            let policy = if dcache_enabled {
                policy_for(mpu, addr)
            } else {
                CachePolicy::Bypass
            };
            if policy == CachePolicy::Bypass {
                if !mem.write_uncached(addr, chunk) {
                    return false;
                }
            } else {
                let set = set_index(addr) % N;
                let mut way = self.lookup(set, addr);
                if policy == CachePolicy::WriteBackWriteAlloc && way.is_none() {
                    way = self.sets[set].fill(addr, mem, &mut self.stats);
                    if way.is_none() {
                        return false;
                    }
                }
                if let Some(way) = way {
                    if !self.sets[set].write(
                        way,
                        addr,
                        chunk,
                        policy == CachePolicy::WriteThrough,
                        mem,
                    ) {
                        return false;
                    }
                } else if !mem.write_uncached(addr, chunk) {
                    return false;
                }
            }
            addr = addr.wrapping_add(len as u32);
            src = rest;
        }
        true
    }

    /// Execute one of the six PoC or set/way data-cache maintenance register writes.
    ///
    /// A missing or already invalid line is a successful no-op. Returns `Ok(false)` if
    /// a writeback fails and `Err(RegisterError::Access)` for an unsupported register.
    pub fn maintain(
        &mut self,
        reg_addr: u32,
        value: u32,
        mem: &mut impl CacheMemory,
    ) -> Result<bool, RegisterError> {
        Ok(match reg_addr {
            0xe000_ef5c => {
                self.invalidate_by_addr(value);
                true
            }
            0xe000_ef60 => {
                self.invalidate_by_set_way(value);
                true
            }
            0xe000_ef68 => self.clean_by_addr(value, mem),
            0xe000_ef6c => self.clean_by_set_way(value, mem),
            0xe000_ef70 => self.clean_invalidate_by_addr(value, mem),
            0xe000_ef74 => self.clean_invalidate_by_set_way(value, mem),
            _ => return Err(RegisterError::Access),
        })
    }

    /// Invalidate the line containing `addr`, discarding dirty data (DCIMVAC).
    pub fn invalidate_by_addr(&mut self, addr: u32) {
        self.sets[set_index(addr) % N].invalidate_matching(addr, &mut self.stats);
    }

    /// Invalidate the line selected by the encoded DCISW operand, discarding dirty data.
    pub fn invalidate_by_set_way(&mut self, operand: u32) {
        let (set, way) = set_way(operand);
        self.sets[set % N].invalidate(way, &mut self.stats);
    }

    /// Clean the line containing `addr` (DCCMVAC). Returns false on a failed writeback.
    pub fn clean_by_addr(&mut self, addr: u32, mem: &mut impl CacheMemory) -> bool {
        self.sets[set_index(addr) % N].clean_matching(addr, false, mem, &mut self.stats)
    }

    /// Clean the line selected by the encoded DCCSW operand. Returns false on a failed writeback.
    pub fn clean_by_set_way(&mut self, operand: u32, mem: &mut impl CacheMemory) -> bool {
        let (set, way) = set_way(operand);
        self.sets[set % N].clean(set, way, false, mem, &mut self.stats)
    }

    /// Clean and invalidate the line containing `addr` (DCCIMVAC).
    ///
    /// Returns false on a failed writeback and retains the dirty line for retry.
    pub fn clean_invalidate_by_addr(&mut self, addr: u32, mem: &mut impl CacheMemory) -> bool {
        self.sets[set_index(addr) % N].clean_matching(addr, true, mem, &mut self.stats)
    }

    /// Clean and invalidate the line selected by the encoded DCCISW operand.
    ///
    /// Returns false on a failed writeback and retains the dirty line for retry.
    pub fn clean_invalidate_by_set_way(
        &mut self,
        operand: u32,
        mem: &mut impl CacheMemory,
    ) -> bool {
        let (set, way) = set_way(operand);
        self.sets[set % N].clean(set, way, true, mem, &mut self.stats)
    }

    fn lookup(&mut self, set: usize, addr: u32) -> Option<usize> {
        let way = self.sets[set].lookup(addr);
        if way.is_some() {
            self.stats.hits = self.stats.hits.saturating_add(1);
        } else {
            self.stats.misses = self.stats.misses.saturating_add(1);
        }
        way
    }
}
