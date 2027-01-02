//! Deep STM32H723 peripheral, D-cache, DMA, NVIC, and FDCAN differential suites.

use core::arch::asm;

use crate::{NVIC_STATE, dsb_isb, read16, read32, read64, write8, write16, write32, write64};

const RCC: u32 = 0x5802_4400;
const PWR: u32 = 0x5802_4800;
const CRS: u32 = 0x4000_8400;
const DBGMCU_APB4FZ1: u32 = 0x5c00_1054;
const OCTOSPIM: u32 = 0x5200_b400;
const EXTI: u32 = 0x5800_0000;
const SYSCFG: u32 = 0x5800_0400;
const GPIOB: u32 = 0x5802_0400;
const GPIOC: u32 = 0x5802_0800;
const GPIOD: u32 = 0x5802_0c00;
const CRC: u32 = 0x5802_4c00;
const DMA1: u32 = 0x4002_0000;
const DMA2: u32 = 0x4002_0400;
const DMAMUX1: u32 = 0x4002_0800;
const TIM1: u32 = 0x4001_0000;
const TIM2: u32 = 0x4000_0000;
const TIM3: u32 = 0x4000_0400;
const TIM5: u32 = 0x4000_0c00;
const TIM12: u32 = 0x4000_1800;
const SPI1: u32 = 0x4001_3000;
const SPI2: u32 = 0x4000_3800;
const SPI3: u32 = 0x4000_3c00;
const I2C1: u32 = 0x4000_5400;
const USART2: u32 = 0x4000_4400;
const USART3: u32 = 0x4000_4800;
const UART5: u32 = 0x4000_5000;
const FDCAN1: u32 = 0x4000_a000;
const FDCAN2: u32 = 0x4000_a400;
const FDCAN3: u32 = 0x4000_d400;
const CAN_RAM: u32 = 0x4000_ac00;
const ADC1: u32 = 0x4002_2000;
const ADC3: u32 = 0x5802_6000;
const BDMA: u32 = 0x5802_5400;
const DMAMUX2: u32 = 0x5802_5800;
const WWDG1: u32 = 0x5000_3000;
const RTC: u32 = 0x5800_4000;
const RNG: u32 = 0x4802_1800;
const USB: u32 = 0x4004_0000;
const MPU: u32 = 0xe000_ed90;
const SCB_ICSR: u32 = 0xe000_ed04;
const SCB_AIRCR: u32 = 0xe000_ed0c;
const SCB_CCR: u32 = 0xe000_ed14;
const SCB_SHPR1: u32 = 0xe000_ed18;
const SCB_DCIMVAC: u32 = 0xe000_ef5c;
const SCB_DCISW: u32 = 0xe000_ef60;
const SCB_DCCMVAC: u32 = 0xe000_ef68;
const SCB_DCCIMVAC: u32 = 0xe000_ef70;
const SCB_DCCISW: u32 = 0xe000_ef74;
const NVIC_ISER: u32 = 0xe000_e100;
const NVIC_ICER: u32 = 0xe000_e180;
const NVIC_ISPR: u32 = 0xe000_e200;
const NVIC_ICPR: u32 = 0xe000_e280;
const NVIC_IPR: u32 = 0xe000_e400;
const NVIC_STIR: u32 = 0xe000_ef00;

const AXI_WB: u32 = 0x2400_0000;
const AXI_NC: u32 = 0x2400_4000;
const AXI_NC_HI: u32 = 0x2401_0000;
const AXI_SRD_BASE: u32 = 0x2401_4000;
const SRAM1_WT: u32 = 0x3000_0000;
const SRAM4: u32 = 0x3800_0000;
const PENDSV_FP_FLAG: u32 = NVIC_STATE + 0x90;

struct Log {
    base: u32,
    count: u32,
}

impl Log {
    fn new(base: u32) -> Self {
        Self { base, count: 0 }
    }

    fn push(&mut self, id: u32, val: u32) {
        if self.count < 4096 {
            let addr = self.base + 8 * self.count;
            write32(addr, id);
            write32(addr + 4, val);
            self.count += 1;
        }
    }
}

fn poll(addr: u32, mask: u32, want: u32, limit: u32) -> u32 {
    for _ in 0..limit {
        let v = read32(addr) & mask;
        if v == want {
            return v;
        }
    }
    u32::MAX
}

fn pulse_reset(rstr_off: u32, mask: u32) {
    write32(RCC + rstr_off, mask);
    dsb_isb();
    write32(RCC + rstr_off, 0);
    dsb_isb();
}

fn ensure_clocks() {
    // Enable PLL1Q = HSI (64 MHz) / 10 * 60 / 8 = 48 MHz if not already locked.
    if read32(RCC) & (1 << 25) == 0 {
        write32(RCC + 0x28, 10 << 4);
        write32(RCC + 0x2c, (1 << 17) | (2 << 2));
        write32(RCC + 0x30, 0x0707_0e3b);
        write32(RCC, read32(RCC) | (1 << 24));
        let _ = poll(RCC, 1 << 25, 1 << 25, 200_000);
    }
    // Kernel clocks: FDCAN=PLL1Q (D2CCIP1R[29:28]=1), USB=PLL1Q (D2CCIP2R[21:20]=1),
    // RNG=PLL1Q (D2CCIP2R[9:8]=1). ADC1 uses synchronous HCLK via ADC12_CCR.CKMODE.
    write32(RCC + 0x50, 1 << 28);
    write32(RCC + 0x54, (1 << 20) | (1 << 8));

    // Enable peripheral clock gates.
    write32(RCC + 0xd4, 1 << 21); // OCTOSPIM
    write32(RCC + 0xd8, (1 << 25) | (1 << 5) | 3); // USB1, ADC12, DMA1, DMA2
    write32(RCC + 0xdc, (1 << 29) | (1 << 6)); // SRAM1, RNG
    write32(RCC + 0xe0, (1 << 24) | (1 << 21) | (1 << 19) | (1 << 3)); // ADC3, BDMA, CRC, GPIOD
    write32(RCC + 0xe4, 1 << 6); // WWDG1
    write32(
        RCC + 0xe8,
        (1 << 21) | (1 << 20) | (1 << 18) | (1 << 17) | (1 << 15) | (1 << 14) | 0x4b,
    ); // I2C1, UART5, USART3, USART2, SPI3, SPI2, TIM12/5/3/2
    write32(RCC + 0xec, (1 << 8) | (1 << 1)); // FDCAN, CRS
    write32(RCC + 0xf0, (1 << 12) | 1); // SPI1, TIM1
    write32(RCC + 0xf4, (1 << 16) | (1 << 1)); // RTCAPB, SYSCFG
    dsb_isb();
}

pub fn run_periph_suites(buf_addr: u32, mask: u32) -> (u32, u32) {
    ensure_clocks();
    let mut log = Log::new(buf_addr);
    if mask & (1 << 0) != 0 {
        suite0_reset_sweep(&mut log);
    }
    if mask & (1 << 1) != 0 {
        suite1_dcache_mpu_dma(&mut log);
    }
    if mask & (1 << 2) != 0 {
        suite2_dma_general(&mut log);
    }
    if mask & (1 << 3) != 0 {
        suite3_nvic_preemption(&mut log);
    }
    if mask & (1 << 4) != 0 {
        suite4_fdcan_loopback(&mut log);
    }
    if mask & (1 << 5) != 0 {
        suite5_deep_peripherals(&mut log);
    }
    if mask & (1 << 6) != 0 {
        suite6_dma_advanced(&mut log);
    }
    if mask & (1 << 7) != 0 {
        suite7_dcache_advanced(&mut log);
    }
    if mask & (1 << 8) != 0 {
        suite8_fdcan_tim_crc_fp(&mut log);
    }
    if mask & (1 << 9) != 0 {
        suite9_extra_peripherals(&mut log);
    }
    if mask & (1 << 10) != 0 {
        suite10_can_wire(&mut log);
    }
    if mask & (1 << 11) != 0 {
        suite11_errata_and_system(&mut log);
    }
    let crc = crate::crc32_mem(buf_addr, log.count * 8);
    (log.count, crc)
}

// ============================================================================
// Suite 0: All-peripheral reset-value sweep after RCC reset
// ============================================================================
fn suite0_reset_sweep(log: &mut Log) {
    pulse_reset(0x88, (1 << 19) | (1 << 3)); // CRC, GPIOD
    pulse_reset(
        0x90,
        (1 << 21) | (1 << 20) | (1 << 18) | (1 << 17) | (1 << 15) | (1 << 14) | 0x4b,
    );
    pulse_reset(0x94, 1 << 8); // FDCAN
    pulse_reset(0x98, (1 << 12) | 1); // SPI1, TIM1
    pulse_reset(0x9c, 1 << 1); // SYSCFG
    pulse_reset(0x80, (1 << 5) | 3); // ADC12, DMA1, DMA2
    pulse_reset(0x84, 1 << 6); // RNG

    log.push(0x0001, read32(RCC + 0x100)); // AHB1LPENR
    log.push(0x0002, read32(RCC + 0x160)); // AHB1LPENR alias
    log.push(0x0003, read32(PWR) & 0xc100);
    log.push(0x0004, read32(SYSCFG + 0x20)); // CCCSR
    log.push(0x0005, read32(SYSCFG + 0x348)); // UR18
    log.push(0x0006, read32(GPIOD)); // MODER
    log.push(0x0007, read32(GPIOD + 0x14)); // ODR
    log.push(0x0008, read32(CRC + 0x14)); // POL
    log.push(0x0009, read32(CRC + 0x10)); // INIT
    log.push(0x000a, read32(TIM1 + 0x2c));
    log.push(0x000b, read32(TIM2 + 0x2c));
    log.push(0x000c, read32(TIM3 + 0x2c));
    log.push(0x000d, read32(TIM5 + 0x2c));
    log.push(0x000e, read32(TIM12 + 0x2c));
    log.push(0x000f, read32(TIM12 + 0x18)); // CCMR1
    log.push(0x0010, read32(SPI1 + 0x08)); // CFG1
    log.push(0x0011, read32(SPI1 + 0x14)); // SR
    log.push(0x0012, read32(SPI2 + 0x08));
    log.push(0x0013, read32(SPI3 + 0x08));
    log.push(0x0014, read32(I2C1 + 0x00));
    log.push(0x0015, read32(I2C1 + 0x18)); // ISR
    log.push(0x0016, read32(USART2 + 0x00));
    log.push(0x0017, read32(USART3 + 0x00));
    log.push(0x0018, read32(UART5 + 0x00));
    log.push(0x0019, read32(DMA1 + 0x00)); // LISR
    log.push(0x001a, read32(DMA1 + 0x24)); // S0FCR
    log.push(0x001b, read32(DMA2 + 0x00)); // LISR
    log.push(0x001c, read32(DMA2 + 0x24)); // S0FCR
    log.push(0x001d, read32(DMAMUX1 + 0x00));
    log.push(0x001e, read32(FDCAN1 + 0x0c)); // DBTP
    log.push(0x001f, read32(FDCAN1 + 0x18) & 3); // CCCR
    log.push(0x0020, read32(FDCAN1 + 0x1c)); // NBTP
    log.push(0x0021, read32(FDCAN1 + 0x90)); // XIDAM (RM0468 §61.5.21)
    log.push(0x0022, read32(FDCAN2 + 0x0c));
    log.push(0x0023, read32(FDCAN3 + 0x0c));
    log.push(0x0024, read32(ADC1 + 0x08)); // CR
    log.push(0x0025, read32(ADC1 + 0x0c)); // CFGR
    log.push(0x0026, read32(ADC1 + 0x10)); // CFGR2
    log.push(0x0027, read32(ADC1 + 0xc0)); // DIFSEL
    log.push(0x0028, read32(RNG + 0x00)); // CR
    log.push(0x0029, read32(RNG + 0x04)); // SR
    log.push(0x002a, read32(USB + 0x50)); // GHWCFG4
    log.push(0x002b, read32(MPU)); // MPU_TYPE
    write32(0xe000_ed84, 0);
    dsb_isb();
    log.push(0x002c, read32(0xe000_ed80) & 0x0fff_ffff); // D CCSIDR
    write32(0xe000_ed84, 1);
    dsb_isb();
    log.push(0x002d, read32(0xe000_ed80) & 0x0fff_ffff); // I CCSIDR
}

// ============================================================================
// Suite 1: Real L1 D-cache + MPU + DMA1 coherency
// ============================================================================
fn dma_m2m(dma: u32, stream: u32, src: u32, dst: u32, ndtr: u32, cr_cfg: u32, fcr: u32) -> u32 {
    let s = dma + 0x10 + 0x18 * stream;
    // Clear stream interrupt flags in LIFCR/HIFCR.
    let (isr_off, ifcr_off, shift) = match stream {
        0 => (0x00, 0x08, 0),
        1 => (0x00, 0x08, 6),
        2 => (0x00, 0x08, 16),
        3 => (0x00, 0x08, 22),
        4 => (0x04, 0x0c, 0),
        5 => (0x04, 0x0c, 6),
        6 => (0x04, 0x0c, 16),
        _ => (0x04, 0x0c, 22),
    };
    write32(s, 0);
    let _ = poll(s, 1, 0, 100_000);
    write32(dma + ifcr_off, 0x3d << shift);
    write32(s + 0x04, ndtr);
    write32(s + 0x08, src);
    write32(s + 0x0c, dst);
    write32(s + 0x14, fcr);
    dsb_isb();
    write32(s, cr_cfg | 1);
    let _ = poll(dma + isr_off, 0x20 << shift, 0x20 << shift, 200_000);
    let flags = (read32(dma + isr_off) >> shift) & 0x3d;
    write32(dma + ifcr_off, 0x3d << shift);
    flags
}

fn dcache_op_all(reg: u32) {
    dsb_isb();
    for way in 0..4u32 {
        for set in 0..256u32 {
            write32(reg, (way << 30) | (set << 5));
        }
    }
    dsb_isb();
}

fn suite1_dcache_mpu_dma(log: &mut Log) {
    pulse_reset(0x80, 3); // reset DMA1/DMA2

    // Pre-initialize backing RAM with D-cache off.
    write32(AXI_WB + 0x00, 0x1111_2222);
    write32(AXI_WB + 0x40, 0x3333_4444);
    write32(AXI_WB + 0x80, 0x1234_0000);
    write32(AXI_WB + 0xc0, 0x5678_0000);
    write32(AXI_NC + 0x00, 0);
    write32(AXI_NC + 0x04, 0);
    write32(AXI_NC + 0x20, 0x5555_6666);
    write32(AXI_NC + 0x24, 0x9999_aaaa);
    write32(AXI_NC + 0x40, 0);
    write32(SRAM1_WT + 0x00, 0x0102_0304);

    // Configure MPU:
    //   R0: 0x2400_0000, 16 KiB, Normal WB-RWA (TEX=1, C=1, B=1 -> 0x030b_001b)
    //   R1: 0x2400_4000, 16 KiB, Normal Non-Cacheable (TEX=1, C=0, B=0 -> 0x0308_001b)
    //   R2: 0x3000_0000, 16 KiB, Normal WT no-WA (TEX=0, C=1, B=0 -> 0x0302_001b)
    write32(MPU + 0x04, 0);
    write32(MPU + 0x08, 0);
    write32(MPU + 0x0c, AXI_WB);
    write32(MPU + 0x10, 0x030b_001b);
    write32(MPU + 0x08, 1);
    write32(MPU + 0x0c, AXI_NC);
    write32(MPU + 0x10, 0x0308_001b);
    write32(MPU + 0x08, 2);
    write32(MPU + 0x0c, SRAM1_WT);
    write32(MPU + 0x10, 0x0302_001b);
    write32(MPU + 0x04, 5); // PRIVDEFENA | ENABLE
    dsb_isb();

    // Invalidate entire L1 D-cache, then enable CCR.DC.
    dcache_op_all(SCB_DCISW);
    write32(SCB_CCR, read32(SCB_CCR) | (1 << 16));
    dsb_isb();

    // M2M 32-bit PINC|MINC|DIR=10 -> (2<<13)|(2<<11)|(1<<10)|(1<<9)|(2<<6) = 0x0000_5680
    const M2M_U32: u32 = (2 << 13) | (2 << 11) | (1 << 10) | (1 << 9) | (2 << 6);

    // 1a. Dirty WB line stays hidden from DMA until DCCMVAC.
    write32(AXI_WB + 0x00, 0xaaaa_bbbb);
    let f1 = dma_m2m(DMA1, 0, AXI_WB + 0x00, AXI_NC + 0x00, 1, M2M_U32, 0x21);
    log.push(0x1001, f1 & 0x30); // HTIF|TCIF
    log.push(0x1002, read32(AXI_NC + 0x00)); // 0x1111_2222 (stale backing RAM!)

    write32(SCB_DCCMVAC, AXI_WB + 0x00);
    dsb_isb();
    let _ = dma_m2m(DMA1, 0, AXI_WB + 0x00, AXI_NC + 0x04, 1, M2M_U32, 0x21);
    log.push(0x1003, read32(AXI_NC + 0x04)); // 0xaaaa_bbbb (cleaned!)

    // 1b. Stale clean WB line hides DMA write until DCIMVAC.
    log.push(0x1004, read32(AXI_WB + 0x40)); // loads clean line (0x3333_4444)
    let _ = dma_m2m(DMA1, 0, AXI_NC + 0x20, AXI_WB + 0x40, 1, M2M_U32, 0x21);
    log.push(0x1005, read32(AXI_WB + 0x40)); // 0x3333_4444 (stale!)
    write32(SCB_DCIMVAC, AXI_WB + 0x40);
    dsb_isb();
    log.push(0x1006, read32(AXI_WB + 0x40)); // 0x5555_6666 (invalidated -> fresh!)

    // 1c. DCCIMVAC flushes dirty data AND invalidates so subsequent DMA write is visible.
    write32(AXI_WB + 0x80, 0x7777_8888);
    write32(SCB_DCCIMVAC, AXI_WB + 0x80);
    dsb_isb();
    let _ = dma_m2m(DMA1, 0, AXI_WB + 0x80, AXI_NC + 0x08, 1, M2M_U32, 0x21);
    log.push(0x1007, read32(AXI_NC + 0x08)); // 0x7777_8888
    let _ = dma_m2m(DMA1, 0, AXI_NC + 0x24, AXI_WB + 0x80, 1, M2M_U32, 0x21);
    log.push(0x1008, read32(AXI_WB + 0x80)); // 0x9999_aaaa (not stale because invalidated!)

    // 1d. DCCISW cleans all dirty lines by set/way.
    write32(AXI_WB + 0xc0, 0xdead_beef);
    dcache_op_all(SCB_DCCISW);
    let _ = dma_m2m(DMA1, 0, AXI_WB + 0xc0, AXI_NC + 0x0c, 1, M2M_U32, 0x21);
    log.push(0x1009, read32(AXI_NC + 0x0c)); // 0xdead_beef

    // 1e. Write-Through region (SRAM1) updates backing RAM immediately without DCCMVAC.
    write32(SRAM1_WT + 0x00, 0xcafe_babe);
    dsb_isb();
    let _ = dma_m2m(DMA1, 0, SRAM1_WT + 0x00, AXI_NC + 0x40, 1, M2M_U32, 0x21);
    log.push(0x100a, read32(AXI_NC + 0x40)); // 0xcafe_babe

    // Clean teardown: disable D-cache & MPU cleanly.
    dcache_op_all(SCB_DCCISW);
    write32(SCB_CCR, read32(SCB_CCR) & !(1 << 16));
    dsb_isb();
    dcache_op_all(SCB_DCISW);
    write32(MPU + 0x04, 0);
    dsb_isb();
    log.push(0x100b, read32(SCB_CCR) & (1 << 16)); // 0
}

// ============================================================================
// Suite 2: General DMA1 & DMA2 (8/16/32-bit, PINC=0 fill, FIFO packing/unpacking)
// ============================================================================
fn suite2_dma_general(log: &mut Log) {
    pulse_reset(0x80, 3);
    let src = AXI_NC + 0x100;
    let dst = AXI_NC + 0x200;

    // 2a. 8-bit M2M copy (13 bytes).
    for i in 0..16u32 {
        write8(src + i, (0xa0 + i) as u8);
        write8(dst + i, 0x55);
    }
    let cr_u8 = (1 << 10) | (1 << 9) | (2 << 6); // MINC|PINC|M2M, 8-bit
    let f = dma_m2m(DMA1, 1, src, dst, 13, cr_u8, 0x21);
    log.push(0x2001, f & 0x30);
    log.push(0x2002, read32(dst)); // a3_a2_a1_a0
    log.push(0x2003, read32(dst + 12)); // 55_55_55_ac
    log.push(0x2004, read32(DMA1 + 0x10 + 0x18 + 4)); // NDTR == 0

    // 2b. 16-bit M2M copy (6 halfwords).
    for i in 0..6u32 {
        write16(src + 2 * i, (0x1200 + i) as u16);
        write16(dst + 2 * i, 0);
    }
    let cr_u16 = (1 << 13) | (1 << 11) | (1 << 10) | (1 << 9) | (2 << 6);
    let f = dma_m2m(DMA1, 2, src, dst, 6, cr_u16, 0x21);
    log.push(0x2005, f & 0x30);
    log.push(0x2006, read32(dst)); // 1201_1200
    log.push(0x2007, read32(dst + 8)); // 1205_1204

    // 2c. 32-bit M2M copy (4 words).
    for i in 0..4u32 {
        write32(src + 4 * i, 0xfeed_0000 + i);
        write32(dst + 4 * i, 0);
    }
    let cr_u32 = (2 << 13) | (2 << 11) | (1 << 10) | (1 << 9) | (2 << 6);
    let f = dma_m2m(DMA1, 3, src, dst, 4, cr_u32, 0x21);
    log.push(0x2008, f & 0x30);
    log.push(0x2009, read32(dst + 0));
    log.push(0x200a, read32(dst + 12));

    // 2d. DMA2 Stream 0 PINC=0 fixed-source fill (4 words).
    write32(src, 0x4242_1337);
    for i in 0..4u32 {
        write32(dst + 4 * i, 0);
    }
    let cr_fill = (2 << 13) | (2 << 11) | (1 << 10) | (2 << 6); // MINC=1, PINC=0
    let f = dma_m2m(DMA2, 0, src, dst, 4, cr_fill, 0x21);
    log.push(0x200b, f & 0x30);
    log.push(0x200c, read32(dst + 0));
    log.push(0x200d, read32(dst + 12));

    // 2e. DMA2 Stream 1 FIFO packing: 16 bytes (PSIZE=8) -> 4 words (MSIZE=32), DMDIS=1, FTH=3.
    for i in 0..16u32 {
        write8(src + i, (0x10 + i) as u8);
    }
    for i in 0..4u32 {
        write32(dst + 4 * i, 0);
    }
    let cr_pack = (2 << 13) | (1 << 10) | (1 << 9) | (2 << 6); // MSIZE=32, PSIZE=8
    let f = dma_m2m(DMA2, 1, src, dst, 16, cr_pack, 0x07); // DMDIS=1, FTH=3 (full)
    log.push(0x200e, f & 0x30);
    log.push(0x200f, read32(dst + 0)); // 1312_1110
    log.push(0x2010, read32(dst + 12)); // 1f1e_1d1c

    // 2f. DMA2 Stream 2 FIFO unpacking: 4 words (PSIZE=32) -> 16 bytes (MSIZE=8), DMDIS=1, FTH=3.
    for i in 0..4u32 {
        write32(src + 4 * i, 0x8070_6050 + i);
    }
    for i in 0..4u32 {
        write32(dst + 4 * i, 0);
    }
    let cr_unpack = (2 << 11) | (1 << 10) | (1 << 9) | (2 << 6); // MSIZE=8, PSIZE=32
    let f = dma_m2m(DMA2, 2, src, dst, 4, cr_unpack, 0x07);
    log.push(0x2011, f & 0x30);
    log.push(0x2012, read32(dst + 0)); // 8070_6050
    log.push(0x2013, read32(dst + 12)); // 8070_6053

    // 2g. DMA2 Stream 3 cross-SRAM (AXI SRAM -> SRAM1) with high priority PL=3.
    write32(SRAM1_WT + 0x100, 0);
    write32(SRAM1_WT + 0x104, 0);
    write32(src + 0, 0x1122_3344);
    write32(src + 4, 0x5566_7788);
    let cr_hi = (3 << 16) | cr_u32;
    let f = dma_m2m(DMA2, 3, src, SRAM1_WT + 0x100, 2, cr_hi, 0x21);
    log.push(0x2014, f & 0x30);
    log.push(0x2015, read32(SRAM1_WT + 0x100));
    log.push(0x2016, read32(SRAM1_WT + 0x104));
}

// ============================================================================
// Suite 3: NVIC PRIMASK, FAULTMASK, BASEPRI, BASEPRI_MAX, PRIGROUP, SHPR, STIR
// ============================================================================
fn nvic_log_push(word: u32) {
    let idx = read32(NVIC_STATE);
    if idx < 32 {
        write32(NVIC_STATE + 8 + 4 * idx, word);
        write32(NVIC_STATE, idx + 1);
    }
}

fn nvic_log_reset() {
    write32(NVIC_STATE, 0);
    write32(NVIC_STATE + 4, 0);
}

pub unsafe extern "C" fn irq_pendsv() {
    let va = read32(SCB_ICSR) & 0x1ff;
    nvic_log_push(0x0100_0000 | va);
    if read32(PENDSV_FP_FLAG) != 0 {
        write32(PENDSV_FP_FLAG, 2);
        // SAFETY: Clobber caller-saved s0..s3 inside Handler mode to verify hardware lazy
        // FP stacking preserves the interrupted Thread mode registers.
        unsafe {
            asm!(
                "vmov s0, {a}",
                "vmov s1, {b}",
                "vmov s2, {c}",
                "vmov s3, {d}",
                a = in(reg) 0xdead_0000u32,
                b = in(reg) 0xdead_0001u32,
                c = in(reg) 0xdead_0002u32,
                d = in(reg) 0xdead_0003u32,
                options(nostack, preserves_flags),
            );
        }
    }
}

pub unsafe extern "C" fn irq_systick() {
    let va = read32(SCB_ICSR) & 0x1ff;
    nvic_log_push(0x0100_0000 | va);
}

pub unsafe extern "C" fn irq_110() {
    let va = read32(SCB_ICSR) & 0x1ff;
    nvic_log_push(0x0100_0000 | va);
    let nested = read32(NVIC_STATE + 4);
    if nested != 0 {
        write32(NVIC_STATE + 4, 0);
        write32(NVIC_STIR, nested);
        dsb_isb();
    }
    nvic_log_push(0x0200_0000 | va);
}

pub unsafe extern "C" fn irq_111() {
    let va = read32(SCB_ICSR) & 0x1ff;
    nvic_log_push(0x0100_0000 | va);
    nvic_log_push(0x0200_0000 | va);
}

pub unsafe extern "C" fn irq_112() {
    let va = read32(SCB_ICSR) & 0x1ff;
    nvic_log_push(0x0100_0000 | va);
    nvic_log_push(0x0200_0000 | va);
}

pub unsafe extern "C" fn irq_113() {
    let va = read32(SCB_ICSR) & 0x1ff;
    nvic_log_push(0x0100_0000 | va);
    nvic_log_push(0x0200_0000 | va);
}

fn set_irq_prio(irq: u32, prio: u8) {
    write8(NVIC_IPR + irq, prio);
}

fn enable_irq(irq: u32) {
    write32(NVIC_ISER + 4 * (irq / 32), 1 << (irq % 32));
}

fn disable_irq(irq: u32) {
    write32(NVIC_ICER + 4 * (irq / 32), 1 << (irq % 32));
}

fn pend_irq(irq: u32) {
    write32(NVIC_ISPR + 4 * (irq / 32), 1 << (irq % 32));
}

fn clear_irq(irq: u32) {
    write32(NVIC_ICPR + 4 * (irq / 32), 1 << (irq % 32));
}

fn set_prigroup(group: u32) {
    write32(SCB_AIRCR, 0x05fa_0000 | ((group & 7) << 8));
    dsb_isb();
}

fn set_basepri(val: u32) {
    // SAFETY: Privileged Thread Mode BASEPRI control.
    unsafe { asm!("msr basepri, {v}", "isb", v = in(reg) val, options(nostack, preserves_flags)) }
}

fn set_basepri_max(val: u32) {
    // SAFETY: Privileged Thread Mode BASEPRI_MAX control.
    unsafe {
        asm!("msr basepri_max, {v}", "isb", v = in(reg) val, options(nostack, preserves_flags))
    }
}

fn get_basepri() -> u32 {
    let out: u32;
    // SAFETY: Privileged Thread Mode BASEPRI read.
    unsafe { asm!("mrs {v}, basepri", v = out(reg) out, options(nostack, preserves_flags)) }
    out
}

fn suite3_nvic_preemption(log: &mut Log) {
    // 3a. SHPR1-3 nibble masking.
    let saved_shpr3 = read32(SCB_SHPR1 + 8);
    write32(SCB_SHPR1 + 8, 0x5f_a3_0000);
    log.push(0x3001, read32(SCB_SHPR1 + 8)); // 0x50a0_0000
    write32(SCB_SHPR1 + 8, saved_shpr3);

    // Prepare IRQs 110..=113.
    for irq in 110..=113 {
        disable_irq(irq);
        clear_irq(irq);
    }
    set_prigroup(0);
    set_irq_prio(110, 0x60);
    set_irq_prio(111, 0x40);
    set_irq_prio(112, 0x20);
    set_irq_prio(113, 0x80);
    for irq in 110..=113 {
        enable_irq(irq);
    }

    // 3b. Priority ordering under PRIMASK release: 112 (0x20), 111 (0x40), 110 (0x60), 113 (0x80).
    nvic_log_reset();
    // SAFETY: Mask, pend all four, then unmask.
    unsafe { asm!("cpsid i", "isb", options(nostack, preserves_flags)) };
    pend_irq(113);
    pend_irq(110);
    pend_irq(112);
    pend_irq(111);
    dsb_isb();
    log.push(0x3002, read32(NVIC_STATE)); // 0 while PRIMASK=1
    // SAFETY: Unmask IRQs.
    unsafe { asm!("cpsie i", "isb", options(nostack, preserves_flags)) };
    dsb_isb();
    let len = read32(NVIC_STATE);
    log.push(0x3003, len); // 8 entries (4 enter + 4 exit)
    for i in 0..8u32 {
        log.push(0x3010 + i, read32(NVIC_STATE + 8 + 4 * i));
    }

    // 3c. BASEPRI = 0x50 allows 111 (0x40) and blocks 110 (0x60).
    nvic_log_reset();
    set_basepri(0x50);
    pend_irq(110);
    pend_irq(111);
    dsb_isb();
    log.push(0x3020, read32(NVIC_STATE)); // 2 (only 111 ran)
    log.push(0x3021, read32(NVIC_STATE + 8)); // ENTER 111 (vect 127)
    set_basepri(0);
    dsb_isb();
    log.push(0x3022, read32(NVIC_STATE)); // 4 (110 now ran)
    log.push(0x3023, read32(NVIC_STATE + 16)); // ENTER 110 (vect 126)

    // 3d. BASEPRI_MAX accepts only stricter non-zero thresholds.
    set_basepri(0x40);
    set_basepri_max(0x80);
    log.push(0x3024, get_basepri()); // stays 0x40
    set_basepri_max(0x20);
    log.push(0x3025, get_basepri()); // tightens to 0x20
    set_basepri_max(0x00);
    log.push(0x3026, get_basepri()); // 0 ignored -> stays 0x20
    set_basepri(0);
    log.push(0x3027, get_basepri()); // cleared to 0

    // 3e. FAULTMASK blocks priority 0x00 IRQ until cleared.
    nvic_log_reset();
    set_irq_prio(112, 0x00);
    // SAFETY: Mask with FAULTMASK, pend IRQ 112, then unmask.
    unsafe { asm!("cpsid f", "isb", options(nostack, preserves_flags)) };
    pend_irq(112);
    dsb_isb();
    log.push(0x3028, read32(NVIC_STATE)); // 0 while FAULTMASK=1
    // SAFETY: Clear FAULTMASK.
    unsafe { asm!("cpsie f", "isb", options(nostack, preserves_flags)) };
    dsb_isb();
    log.push(0x3029, read32(NVIC_STATE)); // 2 after cpsie f
    log.push(0x302a, read32(NVIC_STATE + 8)); // ENTER 112 (vect 128)
    set_irq_prio(112, 0x20);

    // 3f. Nested preemption with PRIGROUP = 0 (110 pends 112 mid-ISR -> 112 preempts 110).
    nvic_log_reset();
    set_prigroup(0);
    write32(NVIC_STATE + 4, 112);
    write32(NVIC_STIR, 110);
    dsb_isb();
    log.push(0x3030, read32(NVIC_STATE)); // 4
    for i in 0..4u32 {
        log.push(0x3031 + i, read32(NVIC_STATE + 8 + 4 * i));
    }

    // 3g. No preemption with PRIGROUP = 7 (all subpriority -> 110 finishes, then 112 tail-chains).
    nvic_log_reset();
    set_prigroup(7);
    write32(NVIC_STATE + 4, 112);
    write32(NVIC_STIR, 110);
    dsb_isb();
    log.push(0x3040, read32(NVIC_STATE)); // 4
    for i in 0..4u32 {
        log.push(0x3041 + i, read32(NVIC_STATE + 8 + 4 * i));
    }

    // Cleanup.
    set_prigroup(0);
    for irq in 110..=113 {
        disable_irq(irq);
        clear_irq(irq);
    }
}

// ============================================================================
// Suite 4: FDCAN1/2/3 internal loopback (11-bit, 29-bit ext, dedicated RX, 64B FD)
// ============================================================================
fn suite4_fdcan_loopback(log: &mut Log) {
    pulse_reset(0x94, 1 << 8); // FDCAN reset

    // Configure FDCAN1 in internal loopback (FDOE|BRSE|TEST|MON + TEST.LBCK).
    write32(FDCAN1 + 0x18, 3);
    let _ = poll(FDCAN1 + 0x18, 3, 3, 100_000);
    write32(FDCAN1 + 0x18, 0x3a3); // FDOE | BRSE | TEST | MON | CCE | INIT
    write32(FDCAN1 + 0x10, 0x10); // TEST.LBCK = 1
    write32(FDCAN1 + 0x1c, 0x0000_0a03); // NBTP: 48MHz / 16TQ = 3 Mbps
    write32(FDCAN1 + 0x0c, 0x0080_0411); // DBTP: TDC=1, DTSEG1=4, DTSEG2=1, DSJW=1
    write32(FDCAN1 + 0x48, 0x0000_0400); // TDCR
    log.push(0x4001, read32(FDCAN1 + 0x0c)); // DBTP with TDC
    log.push(0x4002, read32(FDCAN1 + 0x10) & 0x10); // TEST.LBCK

    // Message RAM layout for FDCAN1:
    //   0x0000: 2 standard filters (8 bytes)
    //   0x0040: 2 extended filters (16 bytes)
    //   0x0100: RX FIFO0 (2 × 72B = 144B)
    //   0x0200: RX FIFO1 (2 × 72B = 144B)
    //   0x0300: Dedicated RX buffers (4 × 72B = 288B)
    //   0x0500: TX buffers (1 dedicated + 2 FIFO × 72B)
    write32(FDCAN1 + 0x80, 0x3c); // GFC: reject non-matching std/ext + reject remote
    write32(FDCAN1 + 0x84, (2 << 16) | 0x0000); // SIDFC
    write32(FDCAN1 + 0x88, (2 << 16) | 0x0040); // XIDFC
    write32(FDCAN1 + 0x90, 0x1fff_ffff); // XIDAM (RM0468 §61.5.21)
    write32(FDCAN1 + 0xa0, (2 << 16) | 0x0100); // RXF0C
    write32(FDCAN1 + 0xb0, (2 << 16) | 0x0200); // RXF1C
    write32(FDCAN1 + 0xac, 0x0300); // RXBC (dedicated RX buffers)
    write32(FDCAN1 + 0xbc, 0x0777); // RXESC: 64-byte FIFO0, FIFO1, RX buffers
    write32(FDCAN1 + 0xc0, (2 << 24) | (1 << 16) | 0x0500); // TXBC: 1 dedicated + 2 FIFO
    write32(FDCAN1 + 0xc8, 7); // TXESC: 64-byte TX buffers

    // Std filter 0: Classic mask ID=0x123, mask=0x7ff -> FIFO0 (SFEC=1, SFT=2)
    write32(
        CAN_RAM + 0x0000,
        (2 << 30) | (1 << 27) | (0x123 << 16) | 0x7ff,
    );
    // Std filter 1: Dual ID=0x321 -> FIFO0
    write32(
        CAN_RAM + 0x0004,
        (1 << 30) | (1 << 27) | (0x321 << 16) | 0x321,
    );
    // Ext filter 0: Range 0x1abc_0000..=0x1abc_ffff -> FIFO1 (EFEC=2, EFT=0)
    write32(CAN_RAM + 0x0040, (2 << 29) | 0x1abc_0000);
    write32(CAN_RAM + 0x0044, 0x1abc_ffff);
    // Ext filter 1: Dedicated RX buffer 3 for exact ID 0x1555_00aa (EFEC=7, EFT=0)
    write32(CAN_RAM + 0x0048, (7 << 29) | 0x1555_00aa);
    write32(CAN_RAM + 0x004c, 3);

    // Leave INIT in two steps (CCE=0, then INIT=0) with FDOE|BRSE|TEST|MON intact.
    write32(FDCAN1 + 0x18, 0x3a1);
    write32(FDCAN1 + 0x18, 0x3a0);
    let _ = poll(FDCAN1 + 0x18, 1, 0, 100_000);

    // 4a. Standard 11-bit classic frame (ID=0x123, 8 bytes) in dedicated TX buf 0 -> FIFO0.
    write32(CAN_RAM + 0x0500, 0x123 << 18);
    write32(CAN_RAM + 0x0504, 8 << 16);
    write32(CAN_RAM + 0x0508, 0xdead_beef);
    write32(CAN_RAM + 0x050c, 0xcafe_babe);
    write32(FDCAN1 + 0xd0, 1);
    log.push(0x4010, poll(FDCAN1 + 0xd8, 1, 1, 500_000)); // TXBTO bit 0
    log.push(0x4011, read32(FDCAN1 + 0xa4) & 0x7f); // RXF0S fill == 1
    // RM0468 §61.4.25: for XTD=0, R0[17:0] is undefined/residual on silicon; mask XTD + ID[28:18].
    log.push(0x4012, read32(CAN_RAM + 0x0100) & 0x5ffc_0000); // ID 0x123 << 18
    log.push(0x4013, read32(CAN_RAM + 0x0108)); // 0xdead_beef
    log.push(0x4014, read32(CAN_RAM + 0x010c)); // 0xcafe_babe
    write32(FDCAN1 + 0xa8, 0); // RXF0A ack index 0
    log.push(0x4015, read32(FDCAN1 + 0xa4) & 0x7f); // fill == 0

    // 4b. Extended 29-bit CAN FD+BRS frame (ID=0x1abc_def5, 12 bytes, DLC=9) -> FIFO1.
    write32(CAN_RAM + 0x0500, (1 << 30) | 0x1abc_def5);
    write32(CAN_RAM + 0x0504, (1 << 21) | (1 << 20) | (9 << 16));
    write32(CAN_RAM + 0x0508, 0x1122_3344);
    write32(CAN_RAM + 0x050c, 0x5566_7788);
    write32(CAN_RAM + 0x0510, 0x99aa_bbcc);
    write32(FDCAN1 + 0xd0, 1);
    log.push(0x4020, poll(FDCAN1 + 0xd8, 1, 1, 500_000));
    log.push(0x4021, read32(FDCAN1 + 0xb4) & 0x7f); // RXF1S fill == 1
    log.push(0x4022, read32(CAN_RAM + 0x0200) & 0x7fff_ffff); // XTD | 0x1abc_def5
    log.push(0x4023, (read32(CAN_RAM + 0x0204) >> 16) & 0x3f); // FDF|BRS|DLC=9 -> 0x39
    log.push(0x4024, read32(CAN_RAM + 0x0208));
    log.push(0x4025, read32(CAN_RAM + 0x0210));
    write32(FDCAN1 + 0xb8, 0); // RXF1A ack

    // 4c. Extended 29-bit frame -> Dedicated RX buffer 3 (NDAT1 bit 3, IR.DRX).
    write32(FDCAN1 + 0x50, 1 << 19); // clear IR.DRX
    write32(CAN_RAM + 0x0500, (1 << 30) | 0x1555_00aa);
    write32(CAN_RAM + 0x0504, 4 << 16);
    write32(CAN_RAM + 0x0508, 0x5a5a_c3c3);
    write32(FDCAN1 + 0xd0, 1);
    log.push(0x4030, poll(FDCAN1 + 0xd8, 1, 1, 500_000));
    log.push(0x4031, read32(FDCAN1 + 0x98)); // NDAT1 == 8 (bit 3)
    log.push(0x4032, (read32(FDCAN1 + 0x50) >> 19) & 1); // IR.DRX == 1
    let rx_buf3 = CAN_RAM + 0x0300 + 3 * 72;
    log.push(0x4033, read32(rx_buf3) & 0x7fff_ffff);
    log.push(0x4034, read32(rx_buf3 + 8)); // 0x5a5a_c3c3
    write32(FDCAN1 + 0x98, 1 << 3); // W1C NDAT1
    log.push(0x4035, read32(FDCAN1 + 0x98)); // 0

    // 4d. 64-byte CAN FD frame written & read via 64-bit STRD/LDRD.
    write32(CAN_RAM + 0x0500, 0x321 << 18);
    write32(CAN_RAM + 0x0504, (1 << 21) | (15 << 16)); // FDF, DLC=15 (64B)
    for q in 0..8u32 {
        let word = 0x0101_0101_0101_0101u64.wrapping_mul(u64::from(q + 1));
        write64(CAN_RAM + 0x0508 + 8 * q, word);
    }
    write32(FDCAN1 + 0xd0, 1);
    let _ = poll(FDCAN1 + 0xd8, 1, 1, 500_000);
    let rxf0_slot1 = CAN_RAM + 0x0100 + 72; // get=1, put=1 -> slot 1
    let first_q = read64(rxf0_slot1 + 8);
    let last_q = read64(rxf0_slot1 + 8 + 56);
    log.push(0x4040, first_q as u32);
    log.push(0x4041, (last_q >> 32) as u32);
    write32(FDCAN1 + 0xa8, 1);

    // 4e. FDCAN2 & FDCAN3 independent internal loopback + NVIC IT0 routing (IRQ 20 & 159).
    for (idx, (base, ram_off, irq)) in [(FDCAN2, 0x0800u32, 20u32), (FDCAN3, 0x0c00u32, 159u32)]
        .into_iter()
        .enumerate()
    {
        write32(base + 0x18, 3);
        let _ = poll(base + 0x18, 3, 3, 100_000);
        write32(base + 0x18, 0x3a3);
        write32(base + 0x10, 0x10);
        write32(base + 0x1c, 0x0000_0a03);
        write32(base + 0x80, 0); // accept non-matching into FIFO0
        write32(base + 0xa0, (1 << 16) | ram_off);
        write32(base + 0xc0, (1 << 24) | (ram_off + 0x100));
        write32(base + 0x54, 1); // IE.RF0NE
        write32(base + 0x58, 0); // ILS -> line 0
        write32(base + 0x5c, 1); // ILE.EINT0
        write32(base + 0x18, 0x3a1);
        write32(base + 0x18, 0x3a0);
        let _ = poll(base + 0x18, 1, 0, 100_000);
        clear_irq(irq);

        write32(CAN_RAM + ram_off + 0x100, (0x200 + idx as u32) << 18);
        write32(CAN_RAM + ram_off + 0x104, 4 << 16);
        write32(CAN_RAM + ram_off + 0x108, 0xface_0000 + idx as u32);
        write32(base + 0xd0, 1);
        let _ = poll(base + 0xd8, 1, 1, 500_000);
        dsb_isb();
        let tag = 0x4050 + 4 * idx as u32;
        log.push(tag + 0, read32(CAN_RAM + ram_off + 8));
        log.push(
            tag + 1,
            (read32(NVIC_ISPR + 4 * (irq / 32)) >> (irq % 32)) & 1,
        );
        write32(base + 0x50, 1);
        let _ = poll(base + 0x50, 1, 0, 10_000);
        clear_irq(irq);
        log.push(
            tag + 2,
            (read32(NVIC_ISPR + 4 * (irq / 32)) >> (irq % 32)) & 1,
        );
    }
}

// ============================================================================
// Suite 5: Deep TIM2, SYSCFG, EXTI, SPI, I2C, USART3, ADC1, RNG, CRC, USB
// ============================================================================
fn suite5_deep_peripherals(log: &mut Log) {
    // 5a. TIM2 16-bit halfword PSC write + 32-bit ARR & CCR2 + UG.
    pulse_reset(0x90, 1); // TIM2RST
    write16(TIM2 + 0x28, 63);
    write32(TIM2 + 0x2c, 0x0010_0000);
    write32(TIM2 + 0x38, 0x0001_2345);
    write32(TIM2 + 0x14, 1); // EGR.UG
    log.push(0x5001, read32(TIM2 + 0x28));
    log.push(0x5002, read32(TIM2 + 0x2c));
    log.push(0x5003, read32(TIM2 + 0x38));
    log.push(0x5004, read32(TIM2 + 0x10) & 1);

    // 5b. SYSCFG CCCSR readiness gated by RCC_CR.CSION/CSIRDY.
    pulse_reset(0x9c, 2); // SYSCFGRST
    write32(RCC, read32(RCC) & !(1 << 7)); // CSION = 0
    let _ = poll(RCC, 1 << 8, 0, 100_000);
    write32(SYSCFG + 0x20, 1); // EN = 1 while CSI off
    log.push(0x5010, read32(SYSCFG + 0x20) & 0x101); // 0x001 (RDY=0)
    write32(RCC, read32(RCC) | (1 << 7)); // CSION = 1
    let _ = poll(RCC, 1 << 8, 1 << 8, 100_000);
    let _ = poll(SYSCFG + 0x20, 1 << 8, 1 << 8, 100_000);
    log.push(0x5011, read32(SYSCFG + 0x20) & 0x101); // 0x101 (RDY=1)
    log.push(0x5012, read32(SYSCFG + 0x348)); // UR18 = 0
    write32(SYSCFG + 0x20, 0);
    write32(RCC, read32(RCC) & !(1 << 7));

    // 5c. EXTI RTSR1/FTSR1/SWIER1/CPUIMR1 matrix.
    write32(EXTI + 0x88, 3);
    write32(EXTI + 0x00, 0);
    write32(EXTI + 0x04, 0);
    write32(EXTI + 0x80, 0xffc0_0003);
    write32(EXTI + 0x08, 1); // untriggered -> ignored
    log.push(0x5020, read32(EXTI + 0x88) & 3);
    write32(EXTI + 0x04, 2); // FTSR1 bit 1
    write32(EXTI + 0x08, 2); // falling-triggered SWIER1 -> fires
    log.push(0x5021, read32(EXTI + 0x88) & 3);
    write32(EXTI + 0x88, 3);
    clear_irq(7);

    // 5d. SPI1 MODF at SPE=0 + SSOE suppression + SSIOP polarity.
    pulse_reset(0x98, 1 << 12);
    write32(SPI1 + 0x0c, (1 << 26) | (1 << 22)); // SSM|MASTER, SSI=0 -> MODF immediately
    log.push(0x5030, read32(SPI1 + 0x0c) & 0x0440_0000); // 0x0400_0000
    log.push(0x5031, read32(SPI1 + 0x14) & 0x200); // 0x200
    write32(SPI1 + 0x18, 0x200);
    write32(SPI1 + 0x0c, (1 << 29) | (1 << 28) | (1 << 26) | (1 << 22)); // SSOE|SSIOP|SSM|MASTER
    write32(SPI1 + 0x00, 0x1001); // SSI=1|SPE=1 -> suppressed by SSOE
    log.push(0x5032, (read32(SPI1) & 1) | (read32(SPI1 + 0x14) & 0x200)); // 1
    write32(SPI1 + 0x00, 0);

    // 5e. USART3 RS-485 DE bits + FIFOEN.
    pulse_reset(0x90, 1 << 18);
    write32(USART3 + 0x0c, 0x0000_0040); // BRR
    write32(USART3 + 0x08, (1 << 15) | (1 << 14)); // CR3: DEP | DEM
    write32(USART3 + 0x00, (1 << 29) | (3 << 21) | (2 << 16)); // FIFOEN | DEAT=3 | DEDT=2
    log.push(0x5040, read32(USART3 + 0x08) & 0xc000);
    log.push(0x5041, read32(USART3 + 0x00) & 0x23ff_0000);

    // 5f. ADC1 wakeup, linear calibration, CFGR2, DIFSEL, ADEN.
    pulse_reset(0x80, 1 << 5);
    write32(ADC1 + 0x308, 1 << 16); // ADC12_CCR.CKMODE = HCLK/1
    write32(ADC1 + 0x08, 0); // exit DEEPPWD
    write32(ADC1 + 0x08, 1 << 28); // ADVREGEN
    write32(ADC1 + 0x10, 0); // CFGR2 = 0
    write32(ADC1 + 0xc0, 0); // DIFSEL = 0
    write32(ADC1 + 0x08, (1 << 31) | (1 << 28) | (1 << 16)); // ADCAL | ADVREGEN | ADCALLIN
    log.push(0x5050, poll(ADC1 + 0x08, 1 << 31, 0, 200_000));
    write32(ADC1 + 0x00, 1); // clear ADRDY
    write32(ADC1 + 0x08, (1 << 28) | 1); // ADEN
    log.push(0x5051, poll(ADC1 + 0x00, 1, 1, 200_000));
    log.push(0x5052, read32(ADC1 + 0x10));
    log.push(0x5053, read32(ADC1 + 0xc0));

    // 5g. RNG CONDRST + keyed HTCR = 0x5a4e.
    pulse_reset(0x84, 1 << 6);
    write32(RNG + 0x00, (1 << 30) | 0x0080_0000);
    write32(RNG + 0x10, 0x1759_0abc);
    log.push(0x5060, read32(RNG + 0x10)); // 0x5a4e
    write32(RNG + 0x00, 0x0080_0000); // release CONDRST

    // 5h. USB GHWCFG4 + CSRST retention.
    write32(PWR + 0x0c, read32(PWR + 0x0c) | (1 << 24)); // USB33DEN
    log.push(0x5070, read32(USB + 0x50)); // 0xe3f0_0030
}

// ============================================================================
// Suite 6: Hardware-triggered DMA1 DBM (double-buffer) & CIRC via live TIM3
// ============================================================================
fn suite6_dma_advanced(log: &mut Log) {
    pulse_reset(0x80, 3); // DMA1/DMA2
    pulse_reset(0x90, 2); // TIM3

    // 6a. TIM3_UP (DMAMUX1 req 27) -> DMA1 Stream 4 Double-Buffer Mode (DBM=1).
    let buf0 = AXI_NC + 0x300;
    let buf1 = AXI_NC + 0x310;
    write16(buf0 + 0, 0x0011);
    write16(buf0 + 2, 0x0022);
    write16(buf1 + 0, 0x0033);
    write16(buf1 + 2, 0x0044);

    // TIM3 at 64 MHz: PSC=63 (1 MHz), ARR=31 (32 us period -> plenty of margin for poll/stop).
    write32(TIM3 + 0x28, 63);
    write32(TIM3 + 0x2c, 31);
    write32(TIM3 + 0x38, 0); // CCR2 = 0
    write32(TIM3 + 0x18, 0x6000); // CH2 PWM1, no preload so CCR2 reflects immediately
    write32(TIM3 + 0x14, 1); // UG loads PSC/ARR
    write32(TIM3 + 0x10, 0); // clear SR
    write32(TIM3 + 0x0c, 1 << 8); // DIER.UDE

    let s4 = DMA1 + 0x10 + 0x18 * 4;
    write32(DMA1 + 0x0c, 0x3d); // HIFCR clear stream 4
    write32(DMAMUX1 + 4 * 4, 27); // req 27 = tim3_up
    write32(s4 + 0x04, 2); // NDTR = 2 halfwords
    write32(s4 + 0x08, TIM3 + 0x38); // PAR = TIM3_CCR2
    write32(s4 + 0x0c, buf0); // M0AR
    write32(s4 + 0x10, buf1); // M1AR
    write32(s4 + 0x14, 0x21); // direct mode
    // DBM | MINC | M2P (1<<6) | MSIZE=16 (1<<13) | PSIZE=16 (1<<11) | EN
    let cr_dbm = (1 << 18) | (1 << 13) | (1 << 11) | (1 << 10) | (1 << 6) | 1;
    write32(s4, cr_dbm);
    write32(TIM3 + 0x00, 0x81); // ARPE | CEN

    let tc1 = poll(DMA1 + 0x04, 1 << 5, 1 << 5, 500_000);
    let ct1 = (read32(s4) >> 19) & 1;
    let ccr_after_buf0 = read32(TIM3 + 0x38);
    write32(DMA1 + 0x0c, 0x3d);

    let tc2 = poll(DMA1 + 0x04, 1 << 5, 1 << 5, 500_000);
    write32(TIM3 + 0x00, 0); // stop TIM3 immediately after 2nd buffer completes
    let ct2 = (read32(s4) >> 19) & 1;
    let ccr_after_buf1 = read32(TIM3 + 0x38);
    write32(s4, 0);
    let _ = poll(s4, 1, 0, 100_000);
    write32(DMA1 + 0x0c, 0x3d);

    log.push(0x6001, tc1); // 0x20
    log.push(0x6002, ct1); // 1 (flipped to M1AR)
    log.push(0x6003, ccr_after_buf0); // 0x22
    log.push(0x6004, tc2); // 0x20
    log.push(0x6005, ct2); // 0 (flipped back to M0AR)
    log.push(0x6006, ccr_after_buf1); // 0x44

    // 6b. TIM3_CH2 (DMAMUX1 req 24) -> DMA1 Stream 5 Circular Mode (CIRC=1).
    pulse_reset(0x90, 2); // TIM3
    let buf_c = AXI_NC + 0x320;
    write16(buf_c + 0, 0x0006);
    write16(buf_c + 2, 0x0007);
    write16(buf_c + 4, 0x0008);
    write16(buf_c + 6, 0x0009);

    write32(TIM3 + 0x28, 63); // 1 MHz
    write32(TIM3 + 0x2c, 31); // 32 us
    write32(TIM3 + 0x38, 5); // initial CCR2 = 5 -> first match fires req 24
    write32(TIM3 + 0x18, 0x6000);
    write32(TIM3 + 0x14, 1);
    write32(TIM3 + 0x10, 0);
    write32(TIM3 + 0x0c, 1 << 10); // DIER.CC2DE

    let s5 = DMA1 + 0x10 + 0x18 * 5;
    write32(DMA1 + 0x0c, 0x3d << 6);
    write32(DMAMUX1 + 4 * 5, 24); // req 24 = tim3_ch2
    write32(s5 + 0x04, 4);
    write32(s5 + 0x08, TIM3 + 0x38);
    write32(s5 + 0x0c, buf_c);
    write32(s5 + 0x14, 0x21);
    let cr_circ = (1 << 13) | (1 << 11) | (1 << 10) | (1 << 8) | (1 << 6) | 1;
    write32(s5, cr_circ);
    write32(TIM3 + 0x00, 1); // CEN

    let _ = poll(DMA1 + 0x04, 1 << 11, 1 << 11, 500_000); // TCIF5
    write32(TIM3 + 0x00, 0); // stop TIM3 immediately
    let hisr5 = (read32(DMA1 + 0x04) >> 6) & 0x30; // HTIF5 | TCIF5
    let ccr_circ = read32(TIM3 + 0x38);
    let en_circ = read32(s5) & 1;
    let ndtr_circ = read32(s5 + 0x04);
    write32(s5, 0);
    let _ = poll(s5, 1, 0, 100_000);
    write32(DMA1 + 0x0c, 0x3d << 6);

    log.push(0x6010, hisr5); // 0x30
    log.push(0x6011, ccr_circ); // 9
    log.push(0x6012, en_circ); // 1 (stays enabled in CIRC)
    log.push(0x6013, ndtr_circ); // 4 (reloaded)
}

// ============================================================================
// Suite 7: Advanced L1 D-cache (5-way set eviction, STRB/STRH, dirty DCIMVAC, MPU SRD)
// ============================================================================
fn suite7_dcache_advanced(log: &mut Log) {
    pulse_reset(0x80, 3);
    const M2M_U32: u32 = (2 << 13) | (2 << 11) | (1 << 10) | (1 << 9) | (2 << 6);

    // Pre-initialize backing RAM with D-cache off.
    // Non-strided Set 0 offsets prevent Cortex-M7's hardware stride prefetcher from
    // speculatively loading a 5th Set 0 line before our explicit 5th write.
    const SET0: [u32; 5] = [0x0000, 0x6000, 0x2000, 0xa000, 0x4000];
    for (i, &off) in SET0.iter().enumerate() {
        write32(AXI_WB + off, 0x1000_0000 + i as u32);
    }
    write32(AXI_WB + 0x20, 0x1122_3344);
    write32(AXI_WB + 0x24, 0x5566_7788);
    write32(AXI_WB + 0x40, 0xaaaa_1111);
    write32(AXI_SRD_BASE + 0x000, 0x0101_0101);
    write32(AXI_SRD_BASE + 0x800, 0x0202_0202);
    for i in 0..8u32 {
        write32(AXI_NC_HI + 4 * i, 0);
    }

    // MPU regions:
    //   R0: 0x2400_0000, 64 KiB, Normal WB-RWA (SIZE=15 -> 0x1f -> 0x030b_001f)
    //   R1: 0x2401_0000, 16 KiB, Normal NC (0x0308_001b)
    //   R2: 0x2401_4000, 16 KiB, Normal NC (0x0308_001b)
    //   R3: 0x2401_4000, 16 KiB, Normal WB-RWA with SRD bit 1 set (subregion 1 disabled -> 0x030b_021b)
    //   R4: 0x0800_0000, 64 KiB, Normal NC (0x0308_001f) so flash literal pools never pollute Set 0.
    write32(MPU + 0x04, 0);
    write32(MPU + 0x08, 0);
    write32(MPU + 0x0c, AXI_WB);
    write32(MPU + 0x10, 0x030b_001f);
    write32(MPU + 0x08, 1);
    write32(MPU + 0x0c, AXI_NC_HI);
    write32(MPU + 0x10, 0x0308_001b);
    write32(MPU + 0x08, 2);
    write32(MPU + 0x0c, AXI_SRD_BASE);
    write32(MPU + 0x10, 0x0308_001b);
    write32(MPU + 0x08, 3);
    write32(MPU + 0x0c, AXI_SRD_BASE);
    write32(MPU + 0x10, 0x030b_021b);
    write32(MPU + 0x08, 4);
    write32(MPU + 0x0c, 0x0800_0000);
    write32(MPU + 0x10, 0x0308_001f);
    write32(MPU + 0x04, 5); // PRIVDEFENA | ENABLE
    dsb_isb();

    dcache_op_all(SCB_DCISW);
    write32(SCB_CCR, read32(SCB_CCR) | (1 << 16));
    dsb_isb();

    // 7a. Pigeonhole 5-way same-set eviction in Set 0:
    // 1 dirty line in an empty set stays cached (0 evictions), while 5 distinct Set 0
    // lines cannot fit in 4 ways so >= 1 dirty line must be written back to backing RAM
    // regardless of Cortex-M7 pseudo-random LFSR vs Plimsoll LRU victim selection.
    write32(AXI_WB + SET0[0], 0x2000_0000);
    let _ = dma_m2m(DMA1, 0, AXI_WB + SET0[0], AXI_NC_HI, 1, M2M_U32, 0x21);
    let evicted_after_1 = u32::from(read32(AXI_NC_HI) == 0x2000_0000);
    log.push(0x7001, evicted_after_1); // 0 (1 line stays cached)

    for (i, &off) in SET0[1..].iter().enumerate() {
        write32(AXI_WB + off, 0x2000_0001 + i as u32);
    }
    let mut evicted_after_5 = 0u32;
    for (i, &off) in SET0[..4].iter().enumerate() {
        let _ = dma_m2m(
            DMA1,
            0,
            AXI_WB + off,
            AXI_NC_HI + 4 * i as u32,
            1,
            M2M_U32,
            0x21,
        );
        if read32(AXI_NC_HI + 4 * i as u32) == 0x2000_0000 + i as u32 {
            evicted_after_5 += 1;
        }
    }
    log.push(0x7002, u32::from(evicted_after_5 >= 1)); // 1 (pigeonhole eviction)

    // 7b. Sub-word STRB + STRH dirty writeback preserving adjacent bytes.
    write8(AXI_WB + 0x21, 0xaa);
    write16(AXI_WB + 0x26, 0xbeef);
    let _ = dma_m2m(DMA1, 0, AXI_WB + 0x20, AXI_NC_HI + 0x10, 2, M2M_U32, 0x21);
    log.push(0x7003, read32(AXI_NC_HI + 0x10)); // 0x1122_3344 (still hidden)
    log.push(0x7004, read32(AXI_NC_HI + 0x14)); // 0x5566_7788 (still hidden)
    write32(SCB_DCCMVAC, AXI_WB + 0x20);
    dsb_isb();
    let _ = dma_m2m(DMA1, 0, AXI_WB + 0x20, AXI_NC_HI + 0x10, 2, M2M_U32, 0x21);
    log.push(0x7005, read32(AXI_NC_HI + 0x10)); // 0x1122_aa44
    log.push(0x7006, read32(AXI_NC_HI + 0x14)); // 0xbeef_7788

    // 7c. DCIMVAC on a dirty line discards dirty bytes without writeback.
    write32(AXI_WB + 0x40, 0xbbbb_2222);
    write32(SCB_DCIMVAC, AXI_WB + 0x40);
    dsb_isb();
    let _ = dma_m2m(DMA1, 0, AXI_WB + 0x40, AXI_NC_HI + 0x18, 1, M2M_U32, 0x21);
    log.push(0x7007, read32(AXI_NC_HI + 0x18)); // 0xaaaa_1111 (backing untouched)
    log.push(0x7008, read32(AXI_WB + 0x40)); // 0xaaaa_1111 (CPU reloads old value)

    // 7d. MPU SRD subregion disable: subregion 0 WB cached, subregion 1 falls through to R2 NC.
    write32(AXI_SRD_BASE + 0x000, 0xdead_0000);
    write32(AXI_SRD_BASE + 0x800, 0xdead_0001);
    dsb_isb();
    let _ = dma_m2m(
        DMA1,
        0,
        AXI_SRD_BASE + 0x000,
        AXI_NC_HI + 0x20,
        1,
        M2M_U32,
        0x21,
    );
    let _ = dma_m2m(
        DMA1,
        0,
        AXI_SRD_BASE + 0x800,
        AXI_NC_HI + 0x24,
        1,
        M2M_U32,
        0x21,
    );
    log.push(0x7009, read32(AXI_NC_HI + 0x20)); // 0x0101_0101 (subregion 0 is WB)
    log.push(0x700a, read32(AXI_NC_HI + 0x24)); // 0xdead_0001 (subregion 1 bypassed R3 -> NC)

    // Clean teardown.
    dcache_op_all(SCB_DCCISW);
    write32(SCB_CCR, read32(SCB_CCR) & !(1 << 16));
    dsb_isb();
    dcache_op_all(SCB_DCISW);
    write32(MPU + 0x04, 0);
    dsb_isb();
}

// ============================================================================
// Suite 8: FDCAN TX FIFO/Queue, XIDAM, HPMS, overflow + TIM1/TIM5 + CRC + lazy FP
// ============================================================================
fn suite8_fdcan_tim_crc_fp(log: &mut Log) {
    // 8a. FDCAN TX FIFO (TFQM=0) vs TX Queue (TFQM=1) arbitration ordering.
    for (mode, tfqm_bit) in [(0u32, 0u32), (1u32, 1u32 << 30)] {
        pulse_reset(0x94, 1 << 8);
        write32(FDCAN1 + 0x18, 3);
        let _ = poll(FDCAN1 + 0x18, 3, 3, 100_000);
        write32(FDCAN1 + 0x18, 0x3a3);
        write32(FDCAN1 + 0x10, 0x10); // TEST.LBCK
        write32(FDCAN1 + 0x1c, 0x0000_0a03);
        write32(FDCAN1 + 0x80, 0); // accept all into FIFO0
        write32(FDCAN1 + 0xa0, (2 << 16) | 0x0100); // RXF0C: 2 elements at 0x100
        write32(FDCAN1 + 0xbc, 0); // 8-byte RX elements (stride 16B)
        write32(FDCAN1 + 0xc0, tfqm_bit | (2 << 24) | 0x0500); // 2 TX FIFO/Queue slots at 0x500
        write32(FDCAN1 + 0xc8, 0); // 8-byte TX elements (stride 16B)
        write32(FDCAN1 + 0x18, 0x3a1);
        write32(FDCAN1 + 0x18, 0x3a0);
        let _ = poll(FDCAN1 + 0x18, 1, 0, 100_000);

        // Slot 0 = ID 0x300, Slot 1 = ID 0x100; submit simultaneously via TXBAR = 3.
        write32(CAN_RAM + 0x0500, 0x300 << 18);
        write32(CAN_RAM + 0x0504, 4 << 16);
        write32(CAN_RAM + 0x0508, 0x0000_0300);
        write32(CAN_RAM + 0x0510, 0x100 << 18);
        write32(CAN_RAM + 0x0514, 4 << 16);
        write32(CAN_RAM + 0x0518, 0x0000_0100);
        write32(FDCAN1 + 0xd0, 3);
        let _ = poll(FDCAN1 + 0xd8, 3, 3, 500_000);
        let _ = poll(FDCAN1 + 0xa4, 0x7f, 2, 500_000);

        let first = read32(CAN_RAM + 0x0108);
        let second = read32(CAN_RAM + 0x0118);
        log.push(0x8001 + 2 * mode, first); // FIFO: 0x300; Queue: 0x100
        log.push(0x8002 + 2 * mode, second); // FIFO: 0x100; Queue: 0x300
    }

    // 8b. FDCAN XIDAM=0x1eff_ffff, GFC reject, HPMS (SFEC=5), and RX FIFO0 blocking overflow.
    pulse_reset(0x94, 1 << 8);
    write32(FDCAN1 + 0x18, 3);
    let _ = poll(FDCAN1 + 0x18, 3, 3, 100_000);
    write32(FDCAN1 + 0x18, 0x3a3);
    write32(FDCAN1 + 0x10, 0x10);
    write32(FDCAN1 + 0x1c, 0x0000_0a03);
    write32(FDCAN1 + 0x80, 0x3c); // GFC: reject non-matching
    write32(FDCAN1 + 0x84, (2 << 16) | 0x0000); // 2 std filters
    write32(FDCAN1 + 0x88, (1 << 16) | 0x0040); // 1 ext filter
    write32(FDCAN1 + 0x90, 0x1eff_ffff); // XIDAM masks off bit 24
    write32(FDCAN1 + 0xa0, (2 << 16) | 0x0100); // RXF0C: 2 slots blocking
    write32(FDCAN1 + 0xb0, (2 << 16) | 0x0200); // RXF1C: 2 slots blocking
    write32(FDCAN1 + 0xbc, 0);
    write32(FDCAN1 + 0xc0, (1 << 16) | 0x0500); // 1 dedicated TX buf
    write32(FDCAN1 + 0xc8, 0);

    // Std filter 0: ID 0x055 -> high-priority + store in FIFO0 (SFEC=5, SFT=1 dual)
    write32(
        CAN_RAM + 0x0000,
        (1 << 30) | (5 << 27) | (0x055 << 16) | 0x055,
    );
    // Std filter 1: ID 0x066 -> FIFO0 (SFEC=1)
    write32(
        CAN_RAM + 0x0004,
        (1 << 30) | (1 << 27) | (0x066 << 16) | 0x066,
    );
    // Ext filter 0: masked ID 0x1023_4567 -> FIFO1 (EFEC=2, EFT=1 dual)
    write32(CAN_RAM + 0x0040, (2 << 29) | 0x1023_4567);
    write32(CAN_RAM + 0x0044, (1 << 30) | 0x1023_4567);

    write32(FDCAN1 + 0x18, 0x3a1);
    write32(FDCAN1 + 0x18, 0x3a0);
    let _ = poll(FDCAN1 + 0x18, 1, 0, 100_000);

    // Send non-matching ID 0x777 -> rejected by GFC.
    write32(CAN_RAM + 0x0500, 0x777 << 18);
    write32(CAN_RAM + 0x0504, 4 << 16);
    write32(CAN_RAM + 0x0508, 0xdead_0777);
    write32(FDCAN1 + 0xd0, 1);
    let _ = poll(FDCAN1 + 0xd8, 1, 1, 500_000);
    log.push(0x8010, read32(FDCAN1 + 0xa4) & 0x7f); // 0 (rejected)

    // Send extended ID 0x1123_4567 (bit 24 masked by XIDAM) -> accepted into FIFO1.
    write32(CAN_RAM + 0x0500, (1 << 30) | 0x1123_4567);
    write32(CAN_RAM + 0x0504, 4 << 16);
    write32(CAN_RAM + 0x0508, 0x1123_4567);
    write32(FDCAN1 + 0xd0, 1);
    let _ = poll(FDCAN1 + 0xd8, 1, 1, 500_000);
    log.push(0x8011, read32(FDCAN1 + 0xb4) & 0x7f); // 1
    log.push(0x8012, read32(CAN_RAM + 0x0208)); // 0x1123_4567

    // Send high-priority ID 0x055 -> sets IR.HPM (bit 8) and HPMS (MSI=2, BIDX=0).
    write32(CAN_RAM + 0x0500, 0x055 << 18);
    write32(CAN_RAM + 0x0504, 4 << 16);
    write32(CAN_RAM + 0x0508, 0x0000_0055);
    write32(FDCAN1 + 0xd0, 1);
    let _ = poll(FDCAN1 + 0xd8, 1, 1, 500_000);
    log.push(0x8013, (read32(FDCAN1 + 0x50) >> 8) & 1); // IR.HPM == 1
    log.push(0x8014, read32(FDCAN1 + 0x94) & 0xffff); // HPMS = 0x0080 (MSI=2, BIDX=0, FIDX=0)

    // Fill 2nd slot with 0x066, then send 3rd frame -> blocking FIFO0 overflow sets IR.RF0L (bit 3).
    for v in [0x0000_0066u32, 0x0000_0067u32] {
        write32(CAN_RAM + 0x0500, 0x066 << 18);
        write32(CAN_RAM + 0x0504, 4 << 16);
        write32(CAN_RAM + 0x0508, v);
        write32(FDCAN1 + 0xd0, 1);
        let _ = poll(FDCAN1 + 0xd8, 1, 1, 500_000);
    }
    log.push(0x8015, read32(FDCAN1 + 0xa4) & 0x7f); // fill stays 2
    log.push(0x8016, (read32(FDCAN1 + 0x50) >> 3) & 1); // IR.RF0L == 1

    // 8c. TIM1 BDTR.MOE + CC1IF and TIM5 32-bit halfword writes.
    pulse_reset(0x98, 1); // TIM1
    write32(TIM1 + 0x28, 0);
    write32(TIM1 + 0x2c, 30);
    write32(TIM1 + 0x34, 10); // CCR1 = 10
    write32(TIM1 + 0x18, 0x68); // CH1 PWM1 + OC1PE
    write32(TIM1 + 0x20, 1); // CC1E
    write32(TIM1 + 0x44, 1 << 15); // BDTR.MOE
    write32(TIM1 + 0x14, 1); // UG
    write32(TIM1 + 0x10, 0); // clear SR
    write32(TIM1 + 0x00, 1); // CEN
    log.push(0x8020, poll(TIM1 + 0x10, 2, 2, 200_000)); // CC1IF == 2
    log.push(0x8021, (read32(TIM1 + 0x44) >> 15) & 1); // MOE == 1
    write32(TIM1 + 0x00, 0);

    pulse_reset(0x90, 1 << 3); // TIM5
    write32(TIM5 + 0x2c, 0xaabb_ccdd);
    let lo = u32::from(read16(TIM5 + 0x2c));
    let hi = u32::from(read16(TIM5 + 0x2e));
    log.push(0x8022, (hi << 16) | lo); // 0xaabb_ccdd
    write16(TIM5 + 0x2c, 0x5678);
    log.push(0x8023, read32(TIM5 + 0x2c)); // 0x0000_5678 (upper lane zeroed on APB1!)
    write32(TIM5 + 0x2c, 0xaabb_ccdd);
    write16(TIM5 + 0x2e, 0x1234);
    log.push(0x8024, read32(TIM5 + 0x2c)); // 0x1234_0000 (lower lane zeroed on APB1!)

    // 8d. Hardware CRC unit: MPEG-2 CRC-32, Ethernet CRC-32 ("123456789"), 16-bit CCITT, IDR.
    pulse_reset(0x88, 1 << 19); // CRC
    write32(CRC + 0x04, 0x5a); // IDR
    write32(CRC + 0x08, 1); // RESET
    write32(CRC + 0x00, 0x1234_5678);
    write32(CRC + 0x00, 0x9abc_def0);
    log.push(0x8030, read32(CRC + 0x00)); // MPEG-2 CRC-32
    log.push(0x8031, read32(CRC + 0x04)); // IDR preserved = 0x5a

    // Ethernet / zlib CRC-32: REV_IN=1 (byte rev = 1<<5), REV_OUT=1 (1<<7), RESET=1.
    write32(CRC + 0x08, (1 << 7) | (1 << 5) | 1);
    write32(CRC + 0x00, 0x3132_3334); // "1234"
    write32(CRC + 0x00, 0x3536_3738); // "5678"
    write8(CRC + 0x00, b'9');
    log.push(0x8032, !read32(CRC + 0x00)); // standard check value 0xcbf4_3926

    // 16-bit CRC-CCITT: POLYSIZE=1 (1<<3), POL=0x1021, INIT=0xffff.
    write32(CRC + 0x14, 0x1021);
    write32(CRC + 0x10, 0xffff);
    write32(CRC + 0x08, (1 << 3) | 1);
    write16(CRC + 0x00, 0x3132);
    write8(CRC + 0x00, 0x33);
    log.push(0x8033, read32(CRC + 0x00));

    // 8e. Lazy FPU stacking across PendSV: clobber s0..s3 inside PendSV, verify Thread restores.
    write32(PENDSV_FP_FLAG, 1);
    let (out0, out1, out2, out3): (u32, u32, u32, u32);
    // SAFETY: Loads s0..s3 in Thread mode, pends PendSV (which writes 0xdead_0000..3 into s0..s3),
    // and reads s0..s3 back after exception return.
    unsafe {
        asm!(
            "vmov s0, {i0}",
            "vmov s1, {i1}",
            "vmov s2, {i2}",
            "vmov s3, {i3}",
            "str {pend}, [{icsr}]",
            "dsb sy",
            "isb sy",
            "vmov {o0}, s0",
            "vmov {o1}, s1",
            "vmov {o2}, s2",
            "vmov {o3}, s3",
            i0 = in(reg) 0x3f80_0000u32,
            i1 = in(reg) 0x4000_0000u32,
            i2 = in(reg) 0x4040_0000u32,
            i3 = in(reg) 0x4080_0000u32,
            pend = in(reg) 1u32 << 28,
            icsr = in(reg) SCB_ICSR,
            o0 = out(reg) out0,
            o1 = out(reg) out1,
            o2 = out(reg) out2,
            o3 = out(reg) out3,
            options(nostack),
        );
    }
    log.push(0x8040, read32(PENDSV_FP_FLAG)); // 2 (PendSV actually ran and clobbered s0..s3)
    log.push(0x8041, out0); // 0x3f80_0000
    log.push(0x8042, out1); // 0x4000_0000
    log.push(0x8043, out2); // 0x4040_0000
    log.push(0x8044, out3); // 0x4080_0000
    write32(PENDSV_FP_FLAG, 0);
}

// ============================================================================
// Suite 9: Standalone Plimsoll `extra` peripherals (BDMA, ADC3, WWDG1, RTC BKP)
// ============================================================================
fn suite9_extra_peripherals(log: &mut Log) {
    // 9a. BDMA + DMAMUX2 on SRAM4 (0x3800_0000): 32-bit and 16-bit MEM2MEM copies.
    pulse_reset(0x88, 1 << 21); // BDMARST
    let src = SRAM4 + 0x000;
    let dst = SRAM4 + 0x100;
    for i in 0..4u32 {
        write32(src + 4 * i, 0xcafe_0000 + i);
        write32(dst + 4 * i, 0);
    }
    write32(BDMA + 0x04, 0xf); // IFCR clear ch0
    write32(DMAMUX2 + 0x00, 17); // route adc3_dma just to verify readback
    log.push(0x9001, read32(DMAMUX2 + 0x00));
    write32(DMAMUX2 + 0x00, 0);

    // Ch0: CNDTR=4, CPAR=src, CM0AR=dst, CCR = MEM2MEM(14)|MSIZE=32(11)|PSIZE=32(9)|MINC(7)|PINC(6)|EN(0)
    write32(BDMA + 0x0c, 4);
    write32(BDMA + 0x10, src);
    write32(BDMA + 0x14, dst);
    write32(
        BDMA + 0x08,
        (1 << 14) | (2 << 10) | (2 << 8) | (1 << 7) | (1 << 6) | 1,
    );
    let isr0 = poll(BDMA + 0x00, 2, 2, 200_000);
    log.push(0x9002, isr0); // TCIF0 = 2
    log.push(0x9003, read32(BDMA + 0x00) & 0xf); // GIF|TCIF|HTIF = 7
    log.push(0x9004, read32(BDMA + 0x0c)); // CNDTR = 0
    log.push(0x9005, read32(dst + 0));
    log.push(0x9006, read32(dst + 12));
    write32(BDMA + 0x08, 0);
    write32(BDMA + 0x04, 0xf);

    // Ch1: 16-bit MEM2MEM (6 halfwords).
    for i in 0..6u32 {
        write16(src + 2 * i, (0x4500 + i) as u16);
        write16(dst + 2 * i, 0);
    }
    let ch1 = BDMA + 0x08 + 0x14;
    write32(ch1 + 0x04, 6);
    write32(ch1 + 0x08, src);
    write32(ch1 + 0x0c, dst);
    write32(
        ch1 + 0x00,
        (1 << 14) | (1 << 10) | (1 << 8) | (1 << 7) | (1 << 6) | 1,
    );
    let _ = poll(BDMA + 0x00, 2 << 4, 2 << 4, 200_000);
    log.push(0x9007, (read32(BDMA + 0x00) >> 4) & 0xf); // 7
    log.push(0x9008, read32(dst + 0)); // 4501_4500
    log.push(0x9009, read32(dst + 8)); // 4505_4504
    write32(ch1 + 0x00, 0);
    write32(BDMA + 0x04, 0xf0);

    // 9b. ADC3 (0x5802_6000) reset, wakeup, linear/offset calibration, enable.
    pulse_reset(0x88, 1 << 24); // ADC3RST
    log.push(0x9010, read32(ADC3 + 0x08)); // CR = DEEPPWD (0x2000_0000)
    log.push(0x9011, read32(ADC3 + 0x0c)); // CFGR = JQDIS (0x8000_0000)
    write32(ADC3 + 0x308, 1 << 16); // ADC3_CCR.CKMODE = HCLK/1
    write32(ADC3 + 0x08, 0); // exit DEEPPWD
    write32(ADC3 + 0x08, 1 << 28); // ADVREGEN
    write32(ADC3 + 0x08, (1 << 31) | (1 << 28)); // ADCAL
    log.push(0x9012, poll(ADC3 + 0x08, 1 << 31, 0, 200_000)); // 0
    write32(ADC3 + 0x00, 1); // clear ADRDY
    write32(ADC3 + 0x08, (1 << 28) | 1); // ADEN
    log.push(0x9013, poll(ADC3 + 0x00, 1, 1, 200_000)); // 1
    write32(ADC3 + 0x30, 18 << 6); // SQR1 rank 1 = ch18 (VREFINT)
    log.push(0x9014, read32(ADC3 + 0x30));

    // 9c. WWDG1 (0x5000_3000): free-running downcounter, CFR window/prescaler, EWIF with WDGA=0.
    write32(WWDG1 + 0x04, 0x7f); // WDGTB=0 (4096 PCLK cycles = 64 us/tick)
    write32(WWDG1 + 0x00, 0x7f); // reload T=0x7f, WDGA=0
    write32(WWDG1 + 0x08, 0); // clear EWIF
    log.push(0x9020, read32(WWDG1 + 0x00)); // 0x7f
    log.push(0x9021, read32(WWDG1 + 0x04)); // 0x7f
    log.push(0x9022, read32(WWDG1 + 0x08)); // 0
    write32(WWDG1 + 0x04, (7 << 11) | 0x60); // WDGTB=7, W=0x60 (no EWI/WDGA)
    log.push(0x9023, read32(WWDG1 + 0x04)); // 0x3860
    // Verify free-running downcounter reaches 0x40 and latches EWIF=1 even with WDGA=0.
    write32(WWDG1 + 0x04, 0x7f); // WDGTB=0
    write32(WWDG1 + 0x00, 0x41); // 1 tick above 0x40 (~64 us)
    write32(WWDG1 + 0x08, 0);
    log.push(0x9024, poll(WWDG1 + 0x08, 1, 1, 200_000)); // 1 (EWIF fired!)
    write32(WWDG1 + 0x08, 0); // clear EWIF

    // 9d. RTC backup registers (PWR.CR1.DBP=1 -> RTC_BKP0R & RTC_BKP31R).
    write32(PWR, read32(PWR) | (1 << 8)); // DBP = 1
    let saved_bkp0 = read32(RTC + 0x50);
    let saved_bkp31 = read32(RTC + 0xcc);
    write32(RTC + 0x50, 0x1357_9bdf);
    write32(RTC + 0xcc, 0x2468_ace0);
    log.push(0x9030, read32(RTC + 0x50));
    log.push(0x9031, read32(RTC + 0xcc));
    write32(RTC + 0x50, saved_bkp0);
    write32(RTC + 0xcc, saved_bkp31);
    write32(PWR, read32(PWR) & !(1 << 8)); // restore DBP = 0 for idempotent reruns
}

// ============================================================================
// Suite 10 (opt-in `--suites can-wire`): Physical wire-level FDCAN1 <-> FDCAN2
// Requires jumpering CAN1_H <-> CAN2_H and CAN1_L <-> CAN2_L on DM-MC02.
// ============================================================================
fn fdcan_setup_wire_node(base: u32, ram_off: u32, nbtp: u32, dbtp: u32, fdoe_brse: bool) {
    let cur = read32(base + 0x18);
    write32(base + 0x18, cur | 1); // CCCR.INIT = 1 (preserve mode bits until CCE = 1)
    let _ = poll(base + 0x18, 1, 1, 200_000);
    write32(base + 0x18, cur | 3); // CCCR.CCE | INIT
    let _ = poll(base + 0x18, 3, 3, 200_000);
    let mode = if fdoe_brse { 0x303 } else { 0x003 };
    write32(base + 0x18, mode);
    write32(base + 0x1c, nbtp);
    write32(base + 0x0c, dbtp);
    write32(base + 0x80, 0); // GFC: accept non-matching std/ext into FIFO0
    write32(base + 0x84, 0); // SIDFC: 0 std filters
    write32(base + 0x88, 0); // XIDFC: 0 ext filters
    write32(base + 0x90, 0x1fff_ffff); // XIDAM
    write32(base + 0xa0, (4 << 16) | ram_off); // RXF0C: 4 × 72B = 288B
    write32(base + 0xbc, 0x0777); // RXESC: 64-byte data fields
    write32(base + 0xc0, 0); // Reset TX FIFO/buffers per Bosch M_CAN §3.1.1
    write32(base + 0xc0, (4 << 16) | (ram_off + 0x180)); // TXBC: 4 dedicated TX buffers
    write32(base + 0xc8, 7); // TXESC: 64-byte TX buffers
    write32(base + 0x50, 0x3fff_ffff); // clear IR
    // Leave INIT in two steps (CCE=0, then INIT=0).
    let no_cce = mode & !2;
    write32(base + 0x18, no_cce);
    write32(base + 0x18, no_cce & !1);
    let _ = poll(base + 0x18, 1, 0, 200_000);
}

fn suite10_can_wire(log: &mut Log) {
    // Enable GPIOB (bit 1), GPIOC (bit 2), GPIOD (bit 3) clocks.
    write32(
        RCC + 0xe0,
        read32(RCC + 0xe0) | (1 << 1) | (1 << 2) | (1 << 3),
    );
    dsb_isb();

    // Drive PC15 (V5_EN) high so DM-MC02's 5V rail for CAN transceivers is powered.
    write32(GPIOC + 0x18, 1 << 15);
    let c_mod = (read32(GPIOC) & !(3 << 30)) | (1 << 30);
    write32(GPIOC, c_mod);

    // Configure PD0 (FDCAN1_RX, AF9) and PD1 (FDCAN1_TX, AF9).
    let d_mod = (read32(GPIOD) & !0xf) | 0xa;
    write32(GPIOD, d_mod);
    write32(GPIOD + 0x08, read32(GPIOD + 0x08) | 0xf); // very high speed
    write32(GPIOD + 0x0c, (read32(GPIOD + 0x0c) & !0xf) | 0x1); // pull-up on PD0 RX
    write32(GPIOD + 0x20, (read32(GPIOD + 0x20) & !0xff) | 0x99); // AF9 on PD0/PD1

    // Configure PB5 (FDCAN2_RX, AF9) and PB6 (FDCAN2_TX, AF9).
    let b_mod = (read32(GPIOB) & !(0xf << 10)) | (0xa << 10);
    write32(GPIOB, b_mod);
    write32(GPIOB + 0x08, read32(GPIOB + 0x08) | (0xf << 10)); // very high speed
    write32(
        GPIOB + 0x0c,
        (read32(GPIOB + 0x0c) & !(0xf << 10)) | (0x1 << 10),
    ); // pull-up PB5
    write32(
        GPIOB + 0x20,
        (read32(GPIOB + 0x20) & !(0xff << 20)) | (0x99 << 20),
    ); // AF9 PB5/PB6
    dsb_isb();

    // Short transceiver settle delay.
    for _ in 0..20_000u32 {
        let _ = read32(GPIOD);
    }

    pulse_reset(0x94, 1 << 8); // FDCAN reset

    // 48 MHz PLL1Q FDCAN kernel clock:
    //   1 Mbit/s nominal: NBRP=0 (/1), NTSEG1=34 (35 TQ), NTSEG2=11 (12 TQ), NSJW=11 (12 TQ)
    //   2 Mbit/s data:    DBRP=0 (/1), DTSEG1=17 (18 TQ), DTSEG2=4 (5 TQ),   DSJW=3 (4 TQ)
    const NBTP_1M: u32 = (11 << 25) | (34 << 8) | 11;
    const DBTP_2M: u32 = (17 << 8) | (4 << 4) | 3;
    const NBTP_250K: u32 = (11 << 25) | (3 << 16) | (34 << 8) | 11;

    const RAM1: u32 = 0x0000;
    const RAM2: u32 = 0x0400;
    fdcan_setup_wire_node(FDCAN1, RAM1, NBTP_1M, DBTP_2M, true);
    fdcan_setup_wire_node(FDCAN2, RAM2, NBTP_1M, DBTP_2M, true);

    // 10a. Classic 11-bit bidirectional exchange (FDCAN1 <-> FDCAN2 at 1 Mbit/s).
    write32(CAN_RAM + RAM1 + 0x180, 0x123 << 18);
    write32(CAN_RAM + RAM1 + 0x184, 8 << 16);
    write32(CAN_RAM + RAM1 + 0x188, 0x1122_3344);
    write32(CAN_RAM + RAM1 + 0x18c, 0x5566_7788);
    write32(FDCAN1 + 0xd0, 1);
    log.push(0xa001, poll(FDCAN1 + 0xd8, 1, 1, 1_000_000)); // TXBTO bit 0
    log.push(0xa002, poll(FDCAN2 + 0xa4, 0x7f, 1, 1_000_000)); // FDCAN2 RXF0S fill == 1
    log.push(0xa003, read32(CAN_RAM + RAM2) & 0x5ffc_0000); // ID 0x123 << 18
    log.push(0xa004, read32(CAN_RAM + RAM2 + 8)); // 0x1122_3344
    log.push(0xa005, read32(CAN_RAM + RAM2 + 12)); // 0x5566_7788
    write32(FDCAN2 + 0xa8, 0);

    write32(CAN_RAM + RAM2 + 0x180, 0x246 << 18);
    write32(CAN_RAM + RAM2 + 0x184, 8 << 16);
    write32(CAN_RAM + RAM2 + 0x188, 0x99aa_bbcc);
    write32(CAN_RAM + RAM2 + 0x18c, 0xddee_ff00);
    write32(FDCAN2 + 0xd0, 1);
    log.push(0xa006, poll(FDCAN2 + 0xd8, 1, 1, 1_000_000));
    log.push(0xa007, poll(FDCAN1 + 0xa4, 0x7f, 1, 1_000_000));
    log.push(0xa008, read32(CAN_RAM + RAM1) & 0x5ffc_0000); // ID 0x246 << 18
    log.push(0xa009, read32(CAN_RAM + RAM1 + 8)); // 0x99aa_bbcc
    log.push(0xa00a, read32(FDCAN1 + 0x40) & 0xffff); // ECR == 0 (0 wire errors)
    write32(FDCAN1 + 0xa8, 0);

    // 10b. Extended 29-bit + 64-byte CAN FD+BRS (1M/2M) over the physical wire.
    write32(CAN_RAM + RAM1 + 0x180, (1 << 30) | 0x1abc_def5);
    write32(CAN_RAM + RAM1 + 0x184, (1 << 21) | (1 << 20) | (15 << 16));
    for w in 0..16u32 {
        write32(CAN_RAM + RAM1 + 0x188 + 4 * w, 0xa500_0000 | w);
    }
    write32(FDCAN1 + 0xd0, 1);
    log.push(0xa010, poll(FDCAN1 + 0xd8, 1, 1, 1_000_000));
    log.push(0xa011, poll(FDCAN2 + 0xa4, 0x7f, 1, 1_000_000));
    let slot = ((read32(FDCAN2 + 0xa4) >> 8) & 0x3f) * 72;
    log.push(0xa012, read32(CAN_RAM + RAM2 + slot) & 0x7fff_ffff); // XTD | 0x1abc_def5
    log.push(0xa013, (read32(CAN_RAM + RAM2 + slot + 4) >> 16) & 0x3f); // FDF|BRS|DLC15 = 0x3f
    log.push(0xa014, read32(CAN_RAM + RAM2 + slot + 8)); // 0xa500_0000
    log.push(0xa015, read32(CAN_RAM + RAM2 + slot + 8 + 60)); // 0xa500_000f
    log.push(0xa016, read32(FDCAN1 + 0x40) & 0xffff); // ECR == 0
    write32(FDCAN2 + 0xa8, (read32(FDCAN2 + 0xa4) >> 8) & 0x3f);

    // 10c. True wire-level arbitration: FDCAN1 transmits a 64B FD blocker (0x050), while both
    // FDCAN1 (0x250) and FDCAN2 (0x150) queue frames so they contend simultaneously at EOF.
    // Lower ID (0x150 on FDCAN2) must win the wire before 0x250!
    write32(CAN_RAM + RAM1 + 0x180, 0x050 << 18); // buf 0: blocker
    write32(CAN_RAM + RAM1 + 0x184, (1 << 21) | (15 << 16)); // 64B FD @ 1M (~600 us)
    write32(CAN_RAM + RAM1 + 0x188, 0xbbbb_0050);
    write32(CAN_RAM + RAM1 + 0x180 + 72, 0x250 << 18); // buf 1: losing ID 0x250
    write32(CAN_RAM + RAM1 + 0x184 + 72, 4 << 16);
    write32(CAN_RAM + RAM1 + 0x188 + 72, 0x2500_cafe);
    write32(CAN_RAM + RAM2 + 0x180, 0x150 << 18); // FDCAN2 buf 0: winning ID 0x150
    write32(CAN_RAM + RAM2 + 0x184, 4 << 16);
    write32(CAN_RAM + RAM2 + 0x188, 0x1500_beef);
    // Start blocker on FDCAN1, immediately followed by competing 0x250 + 0x150!
    write32(FDCAN1 + 0xd0, 1); // blocker starts on wire immediately
    write32(FDCAN1 + 0xd0, 2); // 0x250 waits for blocker EOF
    write32(FDCAN2 + 0xd0, 1); // 0x150 waits for blocker EOF -> contends with 0x250!
    // Wait until FDCAN1 receives 0x150 AND both 0x250/0x150 finish cleanly.
    log.push(0xa020, poll(FDCAN1 + 0xd8, 3, 3, 2_000_000)); // both buf0+buf1 sent
    log.push(0xa021, poll(FDCAN2 + 0xd8, 1, 1, 2_000_000)); // 0x150 sent
    log.push(0xa022, poll(FDCAN1 + 0xa4, 0x7f, 1, 2_000_000)); // FDCAN1 got 0x150
    log.push(0xa023, poll(FDCAN2 + 0xa4, 0x7f, 2, 2_000_000)); // FDCAN2 got 0x050 + 0x250
    let s1 = ((read32(FDCAN1 + 0xa4) >> 8) & 0x3f) * 72;
    log.push(0xa024, read32(CAN_RAM + RAM1 + s1) & 0x5ffc_0000); // 0x150 << 18
    write32(FDCAN1 + 0xa8, (read32(FDCAN1 + 0xa4) >> 8) & 0x3f);
    let s2a = ((read32(FDCAN2 + 0xa4) >> 8) & 0x3f) * 72;
    log.push(0xa025, read32(CAN_RAM + RAM2 + s2a) & 0x5ffc_0000); // 0x050 << 18 first
    write32(FDCAN2 + 0xa8, (read32(FDCAN2 + 0xa4) >> 8) & 0x3f);
    let s2b = ((read32(FDCAN2 + 0xa4) >> 8) & 0x3f) * 72;
    log.push(0xa026, read32(CAN_RAM + RAM2 + s2b) & 0x5ffc_0000); // 0x250 << 18 second
    write32(FDCAN2 + 0xa8, (read32(FDCAN2 + 0xa4) >> 8) & 0x3f);

    // 10d. Real Error-Passive missing-ACK stall: put FDCAN2 into INIT (silent wire),
    // transmit on FDCAN1 -> TEC climbs to 128 (PSR.EP=1, PSR.BO=0), purge stale frame via INIT,
    // reconnect FDCAN2, and verify only the fresh post-recovery frame arrives.
    write32(FDCAN2 + 0x18, read32(FDCAN2 + 0x18) | 1); // FDCAN2 -> INIT (no ACK on wire)
    let _ = poll(FDCAN2 + 0x18, 1, 1, 200_000);
    write32(CAN_RAM + RAM1 + 0x180, 0x111 << 18);
    write32(CAN_RAM + RAM1 + 0x184, 4 << 16);
    write32(CAN_RAM + RAM1 + 0x188, 0x57a1_e001); // stale frame
    write32(FDCAN1 + 0xd0, 1);
    log.push(0xa030, poll(FDCAN1 + 0x44, 1 << 5, 1 << 5, 2_000_000)); // PSR.EP == 1
    log.push(0xa031, (read32(FDCAN1 + 0x44) >> 7) & 1); // PSR.BO == 0
    log.push(0xa032, read32(FDCAN1 + 0x40) & 0xff); // ECR.TEC == 128
    log.push(0xa033, read32(FDCAN1 + 0xcc) & 1); // TXBRP bit 0 still pending
    // Purge stale frame through INIT (mirrors dm-mc02 Error-Passive stall purge) and reconnect.
    write32(FDCAN1 + 0x18, read32(FDCAN1 + 0x18) | 1);
    let _ = poll(FDCAN1 + 0x18, 1, 1, 200_000);
    fdcan_setup_wire_node(FDCAN2, RAM2, NBTP_1M, DBTP_2M, true);
    fdcan_setup_wire_node(FDCAN1, RAM1, NBTP_1M, DBTP_2M, true);
    write32(CAN_RAM + RAM1 + 0x180, 0x112 << 18);
    write32(CAN_RAM + RAM1 + 0x184, 4 << 16);
    write32(CAN_RAM + RAM1 + 0x188, 0xf2e5_0112); // fresh frame
    write32(FDCAN1 + 0xd0, 1);
    log.push(0xa034, poll(FDCAN1 + 0xd8, 1, 1, 1_000_000));
    log.push(0xa035, poll(FDCAN2 + 0xa4, 0x7f, 1, 1_000_000));
    log.push(0xa036, read32(CAN_RAM + RAM2) & 0x5ffc_0000); // 0x112 << 18 (NOT stale 0x111!)
    log.push(0xa037, read32(CAN_RAM + RAM2 + 8)); // 0xf2e5_0112
    write32(FDCAN2 + 0xa8, 0);

    // 10e. Real physical Bus-Off + 128x11 recessive-bit recovery:
    // Put FDCAN2 on a mismatched bitrate (250 kbps) so its active error frames drive FDCAN1
    // past TEC=255 into hardware Bus-Off (PSR.BO=1, CCCR.INIT=1, IR.BO=1).
    fdcan_setup_wire_node(FDCAN2, RAM2, NBTP_250K, DBTP_2M, false);
    write32(FDCAN1 + 0x50, 0x3fff_ffff); // clear IR
    write32(CAN_RAM + RAM1 + 0x180, 0x120 << 18);
    write32(CAN_RAM + RAM1 + 0x184, 8 << 16);
    write32(CAN_RAM + RAM1 + 0x188, 0x57a1_e120);
    write32(CAN_RAM + RAM1 + 0x18c, 0xdead_0120);
    write32(FDCAN1 + 0xd0, 1);
    log.push(0xa040, poll(FDCAN1 + 0x44, 1 << 7, 1 << 7, 4_000_000)); // PSR.BO == 1
    log.push(0xa041, read32(FDCAN1 + 0x18) & 1); // CCCR.INIT == 1 (hardware set on BO)
    log.push(0xa042, (read32(FDCAN1 + 0x50) >> 25) & 1); // IR.BO == 1
    // Restore FDCAN2 to 1 Mbps, purge FDCAN1 stale TX, clear INIT to run 128x11 recessive recovery.
    fdcan_setup_wire_node(FDCAN2, RAM2, NBTP_1M, DBTP_2M, true);
    fdcan_setup_wire_node(FDCAN1, RAM1, NBTP_1M, DBTP_2M, true);
    log.push(0xa043, poll(FDCAN1 + 0x44, 1 << 7, 0, 4_000_000)); // PSR.BO cleared -> 0
    write32(CAN_RAM + RAM1 + 0x180, 0x121 << 18);
    write32(CAN_RAM + RAM1 + 0x184, 4 << 16);
    write32(CAN_RAM + RAM1 + 0x188, 0xf2e5_0121);
    write32(FDCAN1 + 0xd0, 1);
    log.push(0xa044, poll(FDCAN1 + 0xd8, 1, 1, 2_000_000));
    log.push(0xa045, poll(FDCAN2 + 0xa4, 0x7f, 1, 2_000_000));
    log.push(0xa046, read32(CAN_RAM + RAM2) & 0x5ffc_0000); // 0x121 << 18 (NOT stale 0x120!)
    log.push(0xa047, read32(CAN_RAM + RAM2 + 8)); // 0xf2e5_0121
    write32(FDCAN2 + 0xa8, 0);

    // Leave FDCAN in clean reset state.
    pulse_reset(0x94, 1 << 8);
}

// ============================================================================
// Suite 11: STM32H723VG Rev Z ES0491 errata & CRS/DBGMCU/OCTOSPIM silicon checks
// ============================================================================
fn suite11_errata_and_system(log: &mut Log) {
    // 11a. ES0491 Rev 9 §2.21.3: SPI TXP interrupt asserts NVIC IRQ 35 even while SPE == 0.
    //      ES0491 Rev 9 §2.21.4: SPI CFG1 resets CRCSIZE to 7 (8-bit safe default).
    pulse_reset(0x98, 1 << 12); // SPI1RST
    write32(NVIC_ICER + 4, 1 << 3); // mask IRQ 35 (SPI1)
    write32(NVIC_ICPR + 4, 1 << 3);
    dsb_isb();
    log.push(0xb001, read32(SPI1 + 0x14) & 2); // SR.TXP == 1 while SPE == 0
    write32(SPI1 + 0x10, 2); // IER.TXPIE = 1 with SPE == 0
    dsb_isb();
    log.push(0xb002, (read32(NVIC_ISPR + 4) >> 3) & 1); // NVIC IRQ 35 pended!
    write32(SPI1 + 0x10, 0);
    let _ = read32(SPI1 + 0x10); // flush APB2 write before clearing PPB NVIC_ICPR (Arm AN321)
    dsb_isb();
    write32(NVIC_ICPR + 4, 1 << 3);
    dsb_isb();
    log.push(0xb003, (read32(NVIC_ISPR + 4) >> 3) & 1); // cleared cleanly
    log.push(0xb004, (read32(SPI1 + 0x08) >> 16) & 0x1f); // CFG1.CRCSIZE == 7

    // 11b. ES0491 Rev 9 §2.22.3: FDCAN CCCR.DAR + Bus Monitoring TXBAR ignore +
    //      TXBCR/TXBCF/TXBCIE cancellation of an armed TXBRP slot (no peer ACK -> stays pending
    //      until TXBCR cancels it).
    pulse_reset(0x94, 1 << 8); // FDCANRST (keeps FDCAN2/3 in INIT -> silent bus)
    write32(FDCAN1 + 0x18, 1);
    let _ = poll(FDCAN1 + 0x18, 1, 1, 200_000);
    write32(FDCAN1 + 0x18, 3); // INIT | CCE
    write32(FDCAN1 + 0x18, 3 | (1 << 6) | (1 << 5)); // INIT | CCE | DAR | MON
    write32(FDCAN1 + 0x1c, 0x0000_0503);
    write32(FDCAN1 + 0xc0, (2 << 16) | 0x180); // 2 dedicated TX buffers at RAM + 0x180
    write32(FDCAN1 + 0xc8, 0); // 8-byte TX elements
    write32(FDCAN1 + 0xe4, 1); // TXBCIE bit 0
    write32(FDCAN1 + 0x50, 0x3fff_ffff); // clear IR
    write32(FDCAN1 + 0x18, (1 << 6) | (1 << 5)); // leave INIT/CCE with DAR | MON
    let _ = poll(FDCAN1 + 0x18, 1, 0, 200_000);
    log.push(0xb010, (read32(FDCAN1 + 0x18) >> 6) & 1); // CCCR.DAR == 1
    write32(FDCAN1 + 0xd0, 1); // TXBAR ignored in pure MON mode (Rev Z verified)
    dsb_isb();
    log.push(0xb01a, read32(FDCAN1 + 0xcc) & 1); // TXBRP stays 0 in MON
    // Switch to normal mode (DAR=0, MON=0) so TXBAR arms TXBRP and missing ACK holds it pending.
    write32(FDCAN1 + 0x18, (1 << 6) | (1 << 5) | 1); // enter INIT keeping DAR|MON
    let _ = poll(FDCAN1 + 0x18, 1, 1, 200_000);
    write32(FDCAN1 + 0x18, (1 << 6) | (1 << 5) | 3); // enable CCE
    write32(FDCAN1 + 0x18, 3); // clear DAR & MON while CCE == 1
    write32(FDCAN1 + 0x50, 0x3fff_ffff);
    write32(FDCAN1 + 0x18, 0);
    let _ = poll(FDCAN1 + 0x18, 1, 0, 200_000);
    write32(CAN_RAM + 0x180, 0x101 << 18);
    write32(CAN_RAM + 0x184, 4 << 16);
    write32(CAN_RAM + 0x188, 0xdada_0101);
    write32(FDCAN1 + 0xd0, 1); // TXBAR bit 0
    log.push(0xb011, poll(FDCAN1 + 0xcc, 1, 1, 200_000)); // TXBRP bit 0 == 1
    log.push(0xb018, read32(FDCAN1 + 0xdc) & 1); // TXBCF bit 0 == 0 before TXBCR
    log.push(0xb019, (read32(FDCAN1 + 0x50) >> 10) & 1); // IR.TCF == 0 before TXBCR
    write32(FDCAN1 + 0xd4, 1); // TXBCR bit 0: cancel pending buffer
    log.push(0xb012, poll(FDCAN1 + 0xdc, 1, 1, 200_000)); // TXBCF bit 0 == 1
    log.push(0xb013, read32(FDCAN1 + 0xcc) & 1); // TXBRP bit 0 cleared -> 0
    log.push(0xb014, (read32(FDCAN1 + 0x50) >> 10) & 1); // IR.TCF == 1

    // 11c. ES0491 Rev 9 §2.22.2: FDCAN mixed dedicated TX buffer (NDTB=1, ID 0x100) +
    //      TX FIFO (TFQS=2, TFQM=0, slots 1=0x300, 2=0x200) in internal loopback.
    pulse_reset(0x94, 1 << 8);
    write32(FDCAN1 + 0x18, 1);
    let _ = poll(FDCAN1 + 0x18, 1, 1, 200_000);
    write32(FDCAN1 + 0x18, 3);
    write32(FDCAN1 + 0x18, 3 | (1 << 7) | (1 << 5)); // INIT | CCE | TEST | MON
    write32(FDCAN1 + 0x10, 1 << 4); // TEST.LBCK = 1
    write32(FDCAN1 + 0x1c, 0x0000_0503);
    write32(FDCAN1 + 0x80, 0); // GFC: accept all into RXF0
    write32(FDCAN1 + 0xa0, (4 << 16) | 0x000); // RXF0: 4 slots at 0x000
    write32(FDCAN1 + 0xbc, 0); // 8-byte RX elements (stride 16)
    write32(FDCAN1 + 0xc0, (2 << 24) | (1 << 16) | 0x180); // NDTB=1, TFQS=2, TFQM=0
    write32(FDCAN1 + 0xc8, 0); // 8-byte TX elements (stride 16)
    write32(FDCAN1 + 0x18, (1 << 7) | (1 << 5)); // start internal loopback
    let _ = poll(FDCAN1 + 0x18, 1, 0, 200_000);
    // Dedicated buf 0: high-priority 0x100.
    write32(CAN_RAM + 0x180, 0x100 << 18);
    write32(CAN_RAM + 0x184, 4 << 16);
    write32(CAN_RAM + 0x188, 0x0000_0100);
    // TX FIFO slot 1 (head): 0x300.
    write32(CAN_RAM + 0x190, 0x300 << 18);
    write32(CAN_RAM + 0x194, 4 << 16);
    write32(CAN_RAM + 0x198, 0x0000_0300);
    // TX FIFO slot 2 (next): 0x200.
    write32(CAN_RAM + 0x1a0, 0x200 << 18);
    write32(CAN_RAM + 0x1a4, 4 << 16);
    write32(CAN_RAM + 0x1a8, 0x0000_0200);
    write32(FDCAN1 + 0xd0, 0b111); // arm dedicated + both FIFO slots together
    let _ = poll(FDCAN1 + 0xa4, 0x7f, 3, 2_000_000);
    log.push(0xb015, (read32(CAN_RAM + 0x000) >> 18) & 0x7ff);
    log.push(0xb016, (read32(CAN_RAM + 0x010) >> 18) & 0x7ff);
    log.push(0xb017, (read32(CAN_RAM + 0x020) >> 18) & 0x7ff);
    pulse_reset(0x94, 1 << 8);

    // 11d. ES0491 Rev 9 §§2.19.4 & 2.19.5: USART3 CR2.ABREN & CR3.ONEBIT while UE == 0.
    pulse_reset(0x90, 1 << 18); // USART3RST
    write32(USART3 + 0x04, 1 << 20); // CR2.ABREN = 1
    write32(USART3 + 0x08, 1 << 11); // CR3.ONEBIT = 1
    write32(USART3 + 0x0c, 0x100); // BRR
    log.push(0xb020, read32(USART3 + 0x04));
    log.push(0xb021, read32(USART3 + 0x08));
    write32(USART3 + 0x00, 0x0d); // UE | RE | TE
    log.push(0xb022, read32(USART3 + 0x00) & 0x0d);
    pulse_reset(0x90, 1 << 18);

    // 11e. ES0491 Rev 9 §2.1.1 / AN4838: MPU External RAM speculative-access guard regions
    //      (0x6000_0000 and 0x8000_0000, 512 MiB each, XN=1, AP=000, Strongly-Ordered).
    let ext_guard_rasr: u32 = (1 << 28) | (28 << 1) | 1; // 0x1000_0039
    write32(MPU + 0x04, 0); // disable MPU during update
    write32(MPU + 0x08, 6);
    write32(MPU + 0x0c, 0x6000_0000);
    write32(MPU + 0x10, ext_guard_rasr);
    write32(MPU + 0x08, 7);
    write32(MPU + 0x0c, 0x8000_0000);
    write32(MPU + 0x10, ext_guard_rasr);
    write32(MPU + 0x04, 5); // PRIVDEFENA | ENABLE
    dsb_isb();
    write32(MPU + 0x08, 6);
    log.push(0xb030, read32(MPU + 0x0c) & !0x1f);
    log.push(0xb031, read32(MPU + 0x10));
    write32(MPU + 0x08, 7);
    log.push(0xb032, read32(MPU + 0x0c) & !0x1f);
    log.push(0xb033, read32(MPU + 0x10));
    // Clean up temporary regions 6 & 7 and disable MPU.
    write32(MPU + 0x04, 0);
    write32(MPU + 0x08, 6);
    write32(MPU + 0x10, 0);
    write32(MPU + 0x08, 7);
    write32(MPU + 0x10, 0);
    dsb_isb();

    // 11f. CRS, DBGMCU_APB4FZ1, and OCTOSPIM reset & write/readback on silicon.
    pulse_reset(0x94, 1 << 1); // CRSRST
    pulse_reset(0x7c, 1 << 21); // IOMNGRRST (OCTOSPIM)
    log.push(0xb040, read32(CRS + 0x00)); // CRS.CR reset = 0x2000
    log.push(0xb041, read32(CRS + 0x04)); // CRS.CFGR reset = 0x2022_bb7f
    write32(CRS + 0x04, 0x2022_bb70); // writable while CEN == 0
    log.push(0xb043, read32(CRS + 0x04));
    write32(CRS + 0x00, 0x2060); // AUTOTRIMEN | CEN
    log.push(0xb042, read32(CRS + 0x00));
    write32(CRS + 0x04, 0x2022_bb7f); // RM0468 §9.8.2: ignored while CEN == 1
    log.push(0xb049, read32(CRS + 0x04)); // stays 0x2022_bb70
    pulse_reset(0x94, 1 << 1);

    let saved_fz = read32(DBGMCU_APB4FZ1);
    write32(DBGMCU_APB4FZ1, 1 << 18); // IWDG1 freeze bit
    log.push(0xb044, read32(DBGMCU_APB4FZ1) & (1 << 18));
    write32(DBGMCU_APB4FZ1, saved_fz);

    log.push(0xb045, read32(OCTOSPIM + 0x00)); // CR reset = 0
    log.push(0xb046, read32(OCTOSPIM + 0x04)); // P1CR reset = 0x0301_0111
    log.push(0xb047, read32(OCTOSPIM + 0x08)); // P2CR reset = 0x0705_0333
    write32(OCTOSPIM + 0x00, 1); // MUXEN = 1
    log.push(0xb048, read32(OCTOSPIM + 0x00));
    pulse_reset(0x7c, 1 << 21);
}
