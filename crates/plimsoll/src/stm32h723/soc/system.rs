//! PM0253 Rev 6 §§4.3, 4.5–8. DS13313 Rev 5 §§3.1–2.
//! RM0468 Rev 3 §§4.9.1, 9.8, 26.5, 39.7 and 65.5.7.
use super::RegisterError;
use RegisterError::{Access, Configuration, State};

/// CPU operation presented to the MPU.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MpuAccess {
    /// Load.
    Read,
    /// Store.
    Write,
    /// Instruction fetch.
    Execute,
}

/// Highest priority matching MPU region.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    /// Region number, from 0 to 15.
    pub number: u8,
    /// Aligned start of the region.
    pub base: u32,
    /// Region extent, before subregion exclusions.
    pub size_bytes: u64,
    /// Raw attribute and size register.
    pub rasr: u32,
}

/// Architectural DMA and L1 D-cache coherency violation (PM0253 §4.5, AN4839).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheHazard {
    /// DMA1/DMA2 cannot reach Cortex-M7 ITCM (`0x0000_0000..0x0001_0000`) or DTCM
    /// (`0x2000_0000..0x2002_0000`).
    TcmUnreachable,
    /// D2 SRAM1 (`0x3000_0000..0x3000_8000`) was accessed by DMA without its AHB2 clock enabled.
    UnclockedD2Sram,
    /// `SCB.CCR.DC` was enabled before invalidating all 256 sets × 4 ways via `DCISW` or `DCCISW`.
    UninvalidatedDcache,
    /// DMA touched a memory address that is Normal Cacheable while `SCB.CCR.DC == 1`.
    CacheableDmaRegion,
}

impl Region {
    /// Whether XN forbids instruction fetches.
    pub fn execute_never(self) -> bool {
        self.rasr & (1 << 28) != 0
    }

    /// Whether both inner and outer memory are Normal non-cacheable (PM0253 Table 91).
    pub fn non_cacheable(self) -> bool {
        matches!((self.rasr >> 19 & 7, self.rasr >> 16 & 3), (1 | 4, 0))
    }

    /// Whether the region is Strongly-Ordered or Device memory (PM0253 Table 91).
    pub fn is_device(self) -> bool {
        matches!(
            (self.rasr >> 19 & 7, self.rasr >> 16 & 3),
            (0, 0 | 1) | (2, 0)
        )
    }

    /// Whether the region is Normal Cacheable memory (PM0253 Table 91).
    pub fn cacheable(self) -> bool {
        !self.non_cacheable() && !self.is_device()
    }
}

/// Sixteen unified MPU regions, including disabled subregions and background access.
#[derive(Debug, Clone, Default)]
pub struct Mpu {
    ctrl: u32,
    selected: usize,
    regions: [(u32, u32); 16],
}

impl Mpu {
    /// Match enabled regions in descending priority order. Returns None with ENABLE clear.
    pub fn region(&self, addr: u32) -> Option<Region> {
        if self.ctrl & 1 == 0 {
            return None;
        }
        self.regions
            .iter()
            .enumerate()
            .rev()
            .find_map(|(i, &(base, rasr))| {
                let size = 2u64 << (rasr >> 1 & 31);
                let offset = u64::from(addr.checked_sub(base)?);
                if rasr & 1 == 0 || offset >= size {
                    return None;
                }
                if size >= 256 && rasr & (1 << (8 + offset * 8 / size)) != 0 {
                    return None;
                }
                Some(Region {
                    number: i as u8,
                    base,
                    size_bytes: size,
                    rasr,
                })
            })
    }

    /// Whether `addr` is Normal Cacheable under the active MPU regions or PM0253 Table 15 default
    /// memory map (excluding Cortex-M7 ITCM/DTCM, which bypass the L1 cache).
    pub fn is_cacheable(&self, addr: u32) -> bool {
        if let Some(region) = self.region(addr) {
            return region.cacheable();
        }
        // Default Cortex-M7 memory map: Code (0x0000_0000..0x2000_0000) and SRAM
        // (0x2000_0000..0x4000_0000) are Normal Cacheable, except ITCM/DTCM.
        !matches!(addr, 0x0000_0000..=0x0000_ffff | 0x2000_0000..=0x2001_ffff) && addr < 0x4000_0000
    }

    /// Check the MPU contribution to a single address in normal execution.
    /// The caller applies the default memory map when background access is permitted.
    pub fn allows(&self, addr: u32, access: MpuAccess, privileged: bool) -> bool {
        let Some(region) = self.region(addr) else {
            return self.ctrl & 1 == 0 || privileged && self.ctrl & 4 != 0;
        };
        if access == MpuAccess::Execute && region.execute_never() {
            return false;
        }
        let read = access != MpuAccess::Write;
        match region.rasr >> 24 & 7 {
            1 => privileged,
            2 => privileged || read,
            3 => true,
            5 => privileged && read,
            6 | 7 => read,
            _ => false,
        }
    }

    /// Whether unmapped External RAM (`0x6000_0000..=0x9fff_ffff`, FMC/OCTOSPI default
    /// cacheable range) is guarded against Cortex-M7 speculative linefills and fetches
    /// (ST AN4838 §4.3, ES0491 Rev 9 §2.1.1).
    pub fn speculative_external_ram_guarded(&self) -> bool {
        if self.ctrl & 1 == 0 {
            return false;
        }
        [
            0x6000_0000u32,
            0x7000_0000,
            0x8000_0000,
            0x9000_0000,
            0x9fff_ffe0,
        ]
        .into_iter()
        .all(|addr| !self.is_cacheable(addr) && !self.allows(addr, MpuAccess::Execute, true))
    }

    fn read(&self, addr: u32) -> Result<u32, RegisterError> {
        Ok(match addr {
            0xe000_ed90 => 16 << 8,
            0xe000_ed94 => self.ctrl,
            0xe000_ed98 => self.selected as u32,
            0xe000_ed9c => self.regions[self.selected].0 | self.selected as u32,
            0xe000_eda0 => self.regions[self.selected].1,
            _ => return Err(Access),
        })
    }

    fn write(&mut self, addr: u32, v: u32) -> Result<(), RegisterError> {
        match addr {
            0xe000_ed94 if v <= 7 && v & 3 != 2 => self.ctrl = v,
            0xe000_ed98 if v < 16 => self.selected = v as usize,
            0xe000_ed9c => {
                let i = if v & 16 != 0 {
                    (v & 15) as usize
                } else {
                    self.selected
                };
                let base = v & !31;
                validate_region(base, self.regions[i].1)?;
                self.selected = i;
                self.regions[i].0 = base;
            }
            0xe000_eda0 => {
                validate_region(self.regions[self.selected].0, v)?;
                self.regions[self.selected].1 = v;
            }
            0xe000_ed94 | 0xe000_ed98 => return Err(Configuration),
            _ => return Err(Access),
        }
        Ok(())
    }
}

fn validate_region(base: u32, v: u32) -> Result<(), RegisterError> {
    let size = 2u64 << (v >> 1 & 31);
    let tex = v >> 19 & 7;
    let cb = v >> 16 & 3;
    if v & !0x173f_ff3f != 0
        || v >> 24 & 7 == 4
        || matches!((tex, cb), (1, 1 | 2) | (2, 1..=3) | (3, _))
        || v & 1 != 0
            && (size < 32 || !u64::from(base).is_multiple_of(size) || size < 256 && v & 0xff00 != 0)
    {
        return Err(Configuration);
    }
    Ok(())
}

/// System control and fault latches. Cache operations record their last address and operand.
#[derive(Clone, Debug, Default)]
pub struct Scb {
    cpacr: u32,
    ccr: u32,
    shcsr: u32,
    aircr: u32,
    cfsr: u32,
    hfsr: u32,
    mmfar: u32,
    bfar: u32,
    csselr: u32,
    maintenance: Option<(u32, u32)>,
    // 256 sets × 4 ways = 1,024 L1 D-cache lines invalidated since reset.
    dcache_inv_bits: [u64; 16],
    dcache_enabled_dirty: bool,
}

impl Scb {
    /// Last write to ICIALLU or a modeled data-cache maintenance register.
    pub fn last_maintenance(&self) -> Option<(u32, u32)> {
        self.maintenance
    }

    /// Whether the Cortex-M7 L1 data cache is currently enabled (`CCR.DC`, bit 16).
    pub fn dcache_enabled(&self) -> bool {
        self.ccr & (1 << 16) != 0
    }

    /// Whether all 256 sets × 4 ways of the 32 KiB L1 D-cache have been invalidated
    /// by set and way (`DCISW` or `DCCISW`).
    pub fn dcache_fully_invalidated(&self) -> bool {
        self.dcache_inv_bits.iter().all(|&word| word == u64::MAX)
    }

    /// Whether `CCR.DC` was ever transitioned from 0 to 1 before a full invalidation sweep.
    pub fn dcache_enabled_without_invalidation(&self) -> bool {
        self.dcache_enabled_dirty
    }

    /// Record a precise data access violation, including escalation when disabled.
    pub fn memory_fault(&mut self, addr: u32) {
        self.mmfar = addr;
        self.cfsr |= 0x82;
        if self.shcsr & (1 << 16) == 0 {
            self.hfsr |= 1 << 30;
        }
    }

    /// Record a precise data bus error and its valid address.
    pub fn bus_fault(&mut self, addr: u32) {
        self.bfar = addr;
        self.cfsr |= 0x8200;
        if self.shcsr & (1 << 17) == 0 {
            self.hfsr |= 1 << 30;
        }
    }

    fn read(&self, addr: u32) -> Result<u32, RegisterError> {
        Ok(match addr {
            0xe000_ed0c => 0xfa05_0000 | self.aircr,
            0xe000_ed14 => self.ccr | 0x40200,
            0xe000_ed24 => self.shcsr,
            0xe000_ed28 => self.cfsr,
            0xe000_ed2c => self.hfsr,
            0xe000_ed34 => self.mmfar,
            0xe000_ed38 => self.bfar,
            // PM0253 Table 81. Both caches have 32 KiB.
            0xe000_ed80 => {
                if self.csselr == 0 {
                    0xf01f_e019
                } else {
                    0xf03f_e009
                }
            }
            0xe000_ed84 => self.csselr,
            0xe000_ed88 => self.cpacr,
            // PM0253 Rev 6 Table 100 and §§4.8.2–3. Write-only, read as zero.
            0xe000_ef50 | 0xe000_ef5c | 0xe000_ef60 | 0xe000_ef68 | 0xe000_ef6c | 0xe000_ef70
            | 0xe000_ef74 => 0,
            _ => return Err(Access),
        })
    }

    fn write(&mut self, addr: u32, v: u32) -> Result<(), RegisterError> {
        match addr {
            0xe000_ed0c if v >> 16 != 0x05fa => {}
            0xe000_ed0c => self.aircr = masked(v & 0xffff, 0x704)? & 0x700,
            0xe000_ed14 => {
                let next = masked(v, 0x7031b)?;
                if self.ccr & (1 << 16) == 0
                    && next & (1 << 16) != 0
                    && !self.dcache_fully_invalidated()
                {
                    self.dcache_enabled_dirty = true;
                }
                self.ccr = next;
            }
            0xe000_ed24 => self.shcsr = masked(v, 0x7_fd8b)?,
            0xe000_ed28 => self.cfsr &= !v,
            0xe000_ed2c => self.hfsr &= !v,
            0xe000_ed34 => self.mmfar = v,
            0xe000_ed38 => self.bfar = v,
            0xe000_ed84 => self.csselr = masked(v, 1)?,
            0xe000_ed88 if matches!(v, 0 | 0x0050_0000 | 0x00f0_0000) => self.cpacr = v,
            0xe000_ed88 => return Err(Configuration),
            0xe000_ef50 | 0xe000_ef5c | 0xe000_ef60 | 0xe000_ef68 | 0xe000_ef6c | 0xe000_ef70
            | 0xe000_ef74 => {
                if matches!(addr, 0xe000_ef60 | 0xe000_ef74) {
                    // PM0253 Rev 6 §4.8.3: way in bits [31:30], set in bits [12:5].
                    let way = ((v >> 30) & 3) as usize;
                    let set = ((v >> 5) & 0xff) as usize;
                    let idx = way * 256 + set;
                    self.dcache_inv_bits[idx / 64] |= 1 << (idx % 64);
                }
                self.maintenance = Some((addr, v));
            }
            _ => return Err(Access),
        }
        Ok(())
    }
}

fn masked(value: u32, mask: u32) -> Result<u32, RegisterError> {
    if value & !mask != 0 {
        Err(Configuration)
    } else {
        Ok(value)
    }
}

const RNGEN: u32 = 1 << 2;
const RNG_IE: u32 = 1 << 3;
const CONDRST: u32 = 1 << 30;
const HTCR_KEY: u32 = 0x1759_0abc;

/// Deterministic stimulus for RNG_DR. Health-test configuration is stored for readback.
#[derive(Clone, Debug)]
pub struct Rng {
    cr: u32,
    htcr: u32,
    htcr_unlocked: bool,
    state: u32,
}

impl Default for Rng {
    fn default() -> Self {
        Self {
            cr: 0x0080_0000,
            htcr: 0x5a4e,
            htcr_unlocked: false,
            state: 1,
        }
    }
}

impl Rng {
    /// Select the initial state for repeatable output, including a zero seed.
    pub fn seed(&mut self, seed: u32) {
        self.state = seed;
    }

    /// Ready interrupt, sampled while the AHB2 gate is open.
    pub fn interrupt_pending(&self) -> bool {
        self.cr & RNG_IE != 0 && self.ready()
    }

    fn ready(&self) -> bool {
        self.cr & (RNGEN | CONDRST) == RNGEN
    }

    // RM0468 Rev 3 §§39.7.1, 39.7.4. Clearing CONDRST completes synchronously.
    fn read(&mut self, addr: u32) -> Result<u32, RegisterError> {
        let value = match addr {
            0x4802_1800 => self.cr,
            0x4802_1804 => u32::from(self.ready()),
            0x4802_1808 => self.data()?,
            0x4802_1810 if self.htcr_unlocked => self.htcr,
            0x4802_1810 => return Err(State),
            _ => return Err(Access),
        };
        self.htcr_unlocked = false;
        Ok(value)
    }

    fn write(&mut self, addr: u32, value: u32) -> Result<(), RegisterError> {
        match addr {
            0x4802_1800 => {
                self.cr = masked(value, CONDRST | 0x0080_0000 | RNG_IE | RNGEN)? | 0x0080_0000
            }
            0x4802_1810 if value == HTCR_KEY => {
                self.htcr_unlocked = true;
                return Ok(());
            }
            0x4802_1810 if self.htcr_unlocked && self.cr & CONDRST != 0 => self.htcr = value,
            0x4802_1810 => return Err(State),
            _ => return Err(Access),
        }
        self.htcr_unlocked = false;
        Ok(())
    }

    fn data(&mut self) -> Result<u32, RegisterError> {
        if !self.ready() {
            return Err(State);
        }
        self.state = self.state.wrapping_mul(1664525).wrapping_add(1013904223);
        Ok(self.state)
    }
}

/// HSI48 trimming configuration. No synchronization source is attached.
#[derive(Clone, Debug)]
pub struct Crs {
    cr: u32,
    cfgr: u32,
}

impl Default for Crs {
    fn default() -> Self {
        Self {
            cr: 0x2000,
            cfgr: 0x2022_bb7f,
        }
    }
}

/// Debug and watchdog halt control. Retained through system reset.
#[derive(Clone, Debug, Default)]
pub struct Dbgmcu {
    cr: u32,
    freeze: u32,
}

impl Dbgmcu {
    /// Whether the independent watchdog stops during a debug halt.
    pub fn freezes_iwdg(&self) -> bool {
        self.freeze & (1 << 18) != 0
    }
}

/// OCTOSPI I/O manager configuration. No physical mux or arbitration delay.
#[derive(Clone, Debug)]
pub struct OctoSpim {
    regs: [u32; 3],
}

impl Default for OctoSpim {
    fn default() -> Self {
        Self {
            regs: [0, 0x0301_0111, 0x0705_0333],
        }
    }
}

/// FLASH_ACR configuration, without flash timing or programming.
#[derive(Clone, Debug)]
pub struct FlashCtrl {
    acr: u32,
}

impl FlashCtrl {
    /// Current `FLASH_ACR` value (`LATENCY` in bits `[3:0]`, `WRHIGHFREQ` in bits `[5:4]`).
    pub fn acr(&self) -> u32 {
        self.acr
    }
}

impl Default for FlashCtrl {
    fn default() -> Self {
        Self { acr: 0x37 }
    }
}

/// System registers at absolute addresses. The SoC applies peripheral clocks and resets.
#[derive(Clone, Debug, Default)]
pub struct SystemBlock {
    /// CPU memory access policy.
    pub mpu: Mpu,
    /// Core configuration and fault history.
    pub scb: Scb,
    /// Seedable random data source.
    pub rng: Rng,
    /// HSI48 trim settings.
    pub crs: Crs,
    /// Debug freeze settings.
    pub dbgmcu: Dbgmcu,
    /// External memory pin routing.
    pub octospim: OctoSpim,
    /// Flash wait states.
    pub flash: FlashCtrl,
}

impl SystemBlock {
    /// Architectural DMA and L1 D-cache coherency oracle (PM0253 §4.5, AN4839).
    ///
    /// Rejects DMA1/DMA2 buffers in Cortex-M7 ITCM/DTCM, unclocked D2 SRAM1, any range that
    /// touches Normal Cacheable memory while `SCB.CCR.DC == 1`, or any transfer after `CCR.DC`
    /// was enabled without a complete 256-set × 4-way invalidation sweep.
    pub fn check_dma_coherency(
        &self,
        addr: u32,
        len: usize,
        d2_sram1_clocked: bool,
    ) -> Result<(), CacheHazard> {
        if len == 0 {
            return Ok(());
        }
        let end = u64::from(addr) + len as u64;
        // ITCM (0x0000_0000..0x0001_0000) and DTCM (0x2000_0000..0x2002_0000) are CPU-local.
        if (u64::from(addr) < 0x0001_0000 && end > 0)
            || (u64::from(addr) < 0x2002_0000 && end > 0x2000_0000)
        {
            return Err(CacheHazard::TcmUnreachable);
        }
        if !d2_sram1_clocked && u64::from(addr) < 0x3000_8000 && end > 0x3000_0000 {
            return Err(CacheHazard::UnclockedD2Sram);
        }
        if self.scb.dcache_enabled() {
            if self.scb.dcache_enabled_without_invalidation() {
                return Err(CacheHazard::UninvalidatedDcache);
            }
            let mut line = u64::from(addr & !31);
            while line < end {
                if self.mpu.is_cacheable(line as u32) {
                    return Err(CacheHazard::CacheableDmaRegion);
                }
                line += 32;
            }
        }
        Ok(())
    }

    /// Read one implemented word. RNG_DR advances only on a successful read.
    pub fn read32(&mut self, addr: u32) -> Result<u32, RegisterError> {
        Ok(match addr {
            0xe000_ed90..=0xe000_eda0 => self.mpu.read(addr)?,
            0x4802_1800..=0x4802_1810 => self.rng.read(addr)?,
            0x4000_8400 => self.crs.cr,
            0x4000_8404 => self.crs.cfgr,
            0x4000_8408 => 0,
            0x5c00_1004 => self.dbgmcu.cr,
            0x5c00_1054 => self.dbgmcu.freeze,
            0x5200_b400 | 0x5200_b404 | 0x5200_b408 => self.octospim.regs[(addr as usize & 15) / 4],
            0x5200_2000 => self.flash.acr,
            _ => self.scb.read(addr)?,
        })
    }

    /// Write one word. Reject reserved settings and unsupported addresses before mutation.
    pub fn write32(&mut self, addr: u32, v: u32) -> Result<(), RegisterError> {
        match addr {
            0xe000_ed90..=0xe000_eda0 => self.mpu.write(addr, v)?,
            0x4802_1800..=0x4802_1810 => self.rng.write(addr, v)?,
            0x4000_8400 => self.crs.cr = masked(v, 0x3f6f)?,
            // RM0468 §9.8.2 (verified on STM32H723VG Rev Z): CRS_CFGR is write-protected
            // (writes ignored) while CRS_CR.CEN (bit 5) is set.
            0x4000_8404 if self.crs.cr & (1 << 5) != 0 => {}
            0x4000_8404 if v >> 28 & 3 == 3 => return Err(Configuration),
            0x4000_8404 => self.crs.cfgr = masked(v, 0xb7ff_ffff)?,
            0x4000_840c => {
                masked(v, 15)?;
            }
            0x5c00_1004 => self.dbgmcu.cr = masked(v, 0x1070_0007)?,
            0x5c00_1054 => self.dbgmcu.freeze = masked(v, 1 << 18)?,
            0x5200_b400 => self.octospim.regs[0] = masked(v, 0xff_0001)?,
            0x5200_b404 | 0x5200_b408 => {
                self.octospim.regs[(addr as usize & 15) / 4] = masked(v, 0x0707_0333)?
            }
            0x5200_2000 => self.flash.acr = masked(v, 63)?,
            _ => self.scb.write(addr, v)?,
        }
        Ok(())
    }
}
