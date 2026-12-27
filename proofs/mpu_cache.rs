//! PM0253 Rev 6 §§4.5–8, Table 91. RM0468 Rev 3 Table 6, §§8.7.41, 15.3. DMA1/DMA2 buffers.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{CacheHazard, SystemBlock};

const SRAM1: u32 = 0x3000_0000;
const SRAM1_END: u32 = SRAM1 + 0x8000;
const CCR: u32 = 0xe000_ed14;
const RBAR: u32 = 0xe000_ed9c;
const RASR: u32 = 0xe000_eda0;

fn sram1_region(non_cacheable: bool) -> SystemBlock {
    let mut system = SystemBlock::default();
    // Full access, SIZE=14 (32 KiB). Normal non-cacheable or write-back.
    let attributes = if non_cacheable {
        0x0308_001d
    } else {
        0x0303_001d
    };
    system.write32(RBAR, SRAM1 | 0x10).unwrap();
    system.write32(RASR, attributes).unwrap();
    system.write32(0xe000_ed94, 5).unwrap();
    system
}

#[kani::proof]
#[kani::unwind(17)]
fn higher_priority_region_wins_unless_subregion_disabled() {
    let addr: u32 = kani::any();
    let srd: u8 = kani::any();
    kani::assume((SRAM1..SRAM1_END).contains(&addr));

    let mut system = sram1_region(false);
    system.write32(RBAR, SRAM1 | 0x11).unwrap();
    system
        .write32(RASR, 0x0308_001d | (u32::from(srd) << 8))
        .unwrap();

    let disabled = srd & (1 << ((addr - SRAM1) >> 12)) != 0;
    assert_eq!(system.mpu.region(addr).unwrap().number, u8::from(!disabled));
    assert_eq!(system.mpu.is_cacheable(addr), disabled);
}

fn buffer() -> (u32, u32) {
    let addr: u32 = kani::any();
    let len: u32 = kani::any();
    kani::assume((1..=256).contains(&len));
    kani::assume(addr <= u32::MAX - (len - 1));
    (addr, len)
}

#[kani::proof]
#[kani::unwind(17)]
fn dma_coherency_always_flags_tcm_and_unclocked_d2_and_cacheable_regions() {
    let (addr, len) = buffer();
    let last = addr + (len - 1);
    let d2_clocked: bool = kani::any();
    let mpu_non_cacheable: bool = kani::any();
    let mut system = sram1_region(mpu_non_cacheable);
    // Check the predicate for CacheableDmaRegion separately from the 1024 DCISW writes.
    if (SRAM1..SRAM1_END).contains(&addr) {
        assert_eq!(system.mpu.is_cacheable(addr), !mpu_non_cacheable);
    }
    let reachability = if addr <= 0xffff || addr <= 0x2001_ffff && last >= 0x2000_0000 {
        Err(CacheHazard::TcmUnreachable)
    } else if !d2_clocked && addr < SRAM1_END && last >= SRAM1 {
        Err(CacheHazard::UnclockedD2Sram)
    } else {
        Ok(())
    };
    assert_eq!(
        system.check_dma_coherency(addr, len as usize, d2_clocked),
        reachability
    );
    system.write32(CCR, 1 << 16).unwrap();
    assert_eq!(
        system.check_dma_coherency(addr, len as usize, d2_clocked),
        reachability.and(Err(CacheHazard::UninvalidatedDcache))
    );
}
