//! Deep STM32H723 peripheral, D-cache, DMA, NVIC, and FDCAN differential suites.

use core::arch::asm;

use crate::{NVIC_STATE, dsb_isb, read32, read64, write8, write16, write32, write64};

const RCC: u32 = 0x5802_4400;
const PWR: u32 = 0x5802_4800;
const EXTI: u32 = 0x5800_0000;
const SYSCFG: u32 = 0x5800_0400;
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
const SRAM1_WT: u32 = 0x3000_0000;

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
    write32(RCC + 0xd8, (1 << 25) | (1 << 5) | 3); // USB1, ADC12, DMA1, DMA2
    write32(RCC + 0xdc, (1 << 29) | (1 << 6)); // SRAM1, RNG
    write32(RCC + 0xe0, (1 << 19) | (1 << 3)); // CRC, GPIOD
    write32(
        RCC + 0xe8,
        (1 << 21) | (1 << 20) | (1 << 18) | (1 << 17) | (1 << 15) | (1 << 14) | 0x4b,
    ); // I2C1, UART5, USART3, USART2, SPI3, SPI2, TIM12/5/3/2
    write32(RCC + 0xec, 1 << 8); // FDCAN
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
