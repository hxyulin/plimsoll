//! Wire protocol shared between `hw-diff` host and bare-metal STM32H723 guest.

pub use hw_diff_gen::{
    FNV_OFFSET_BASIS, ISA_CASE_SIZE, IsaCase, MAX_STREAM_CHUNKS, STREAM_CHUNK_SIZE,
};

pub const MAILBOX: u32 = 0x2000_0000;
pub const PAYLOAD: u32 = 0x2000_0100;

pub const MAGIC: u32 = 0x4857_4431; // "HWD1"
pub const BUILD_ID: u32 = 0x0001_000b;

#[allow(dead_code)]
pub const CMD_PING: u32 = 1;
pub const CMD_ISA_BATCH: u32 = 2;
pub const CMD_PERIPH_SUITE: u32 = 3;
#[allow(dead_code)]
pub const CMD_MEM_SCRIPT: u32 = 4;
pub const CMD_ISA_STREAM: u32 = 5;

pub const MAX_ISA_CASES: usize = 64;

pub const SUITE_RESET: u32 = 1 << 0;
pub const SUITE_DCACHE: u32 = 1 << 1;
pub const SUITE_DMA: u32 = 1 << 2;
pub const SUITE_NVIC: u32 = 1 << 3;
pub const SUITE_FDCAN: u32 = 1 << 4;
pub const SUITE_DEEP: u32 = 1 << 5;
pub const SUITE_DMA_ADV: u32 = 1 << 6;
pub const SUITE_DCACHE_ADV: u32 = 1 << 7;
pub const SUITE_FDCAN_TIM: u32 = 1 << 8;
pub const SUITE_EXTRA: u32 = 1 << 9;
pub const SUITE_CAN_WIRE: u32 = 1 << 10;
pub const SUITE_ERRATA: u32 = 1 << 11;
pub const SUITE_ALL: u32 = 0x3ff | SUITE_ERRATA;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MailboxHeader {
    pub magic: u32,
    pub cmd: u32,
    pub arg0: u32,
    pub arg1: u32,
    pub seq: u32,
    pub status: u32,
    pub out_count: u32,
    pub out_crc32: u32,
    pub chip_idcode: u32,
    pub chip_cpuid: u32,
    pub chip_flash_kb: u32,
    pub build_id: u32,
}

impl MailboxHeader {
    pub fn from_words(w: &[u32]) -> Self {
        Self {
            magic: w[0],
            cmd: w[1],
            arg0: w[2],
            arg1: w[3],
            seq: w[4],
            status: w[5],
            out_count: w[6],
            out_crc32: w[7],
            chip_idcode: w[8],
            chip_cpuid: w[9],
            chip_flash_kb: w[10],
            build_id: w[11],
        }
    }
}

pub fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for &b in bytes {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

pub fn bytes_to_words(bytes: &[u8]) -> Vec<u32> {
    assert!(bytes.len().is_multiple_of(4));
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|&c| u32::from_le_bytes(c))
        .collect()
}

pub fn decode_records(bytes: &[u8]) -> Vec<(u32, u32)> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|c| {
            (
                u32::from_le_bytes(c[0..4].try_into().unwrap()),
                u32::from_le_bytes(c[4..8].try_into().unwrap()),
            )
        })
        .collect()
}

pub fn decode_digests(bytes: &[u8]) -> Vec<u64> {
    bytes
        .as_chunks::<8>()
        .0
        .iter()
        .map(|&c| u64::from_le_bytes(c))
        .collect()
}

pub fn record_name(id: u32) -> &'static str {
    match id {
        0x0001 => "reset: RCC.AHB1LPENR",
        0x0002 => "reset: RCC.AHB1LPENR alias",
        0x0003 => "reset: PWR.CR1",
        0x0004 => "reset: SYSCFG.CCCSR",
        0x0005 => "reset: SYSCFG.UR18",
        0x0006 => "reset: GPIOD.MODER",
        0x0007 => "reset: GPIOD.ODR",
        0x0008 => "reset: CRC.POL",
        0x0009 => "reset: CRC.INIT",
        0x000a => "reset: TIM1.ARR",
        0x000b => "reset: TIM2.ARR",
        0x000c => "reset: TIM3.ARR",
        0x000d => "reset: TIM5.ARR",
        0x000e => "reset: TIM12.ARR",
        0x000f => "reset: TIM12.CCMR1",
        0x0010 => "reset: SPI1.CFG1",
        0x0011 => "reset: SPI1.SR",
        0x0012 => "reset: SPI2.CFG1",
        0x0013 => "reset: SPI3.CFG1",
        0x0014 => "reset: I2C1.CR1",
        0x0015 => "reset: I2C1.ISR",
        0x0016 => "reset: USART2.CR1",
        0x0017 => "reset: USART3.CR1",
        0x0018 => "reset: UART5.CR1",
        0x0019 => "reset: DMA1.LISR",
        0x001a => "reset: DMA1.S0FCR",
        0x001b => "reset: DMA2.LISR",
        0x001c => "reset: DMA2.S0FCR",
        0x001d => "reset: DMAMUX1.C0CR",
        0x001e => "reset: FDCAN1.DBTP",
        0x001f => "reset: FDCAN1.CCCR",
        0x0020 => "reset: FDCAN1.NBTP",
        0x0021 => "reset: FDCAN1.XIDAM",
        0x0022 => "reset: FDCAN2.DBTP",
        0x0023 => "reset: FDCAN3.DBTP",
        0x0024 => "reset: ADC1.CR",
        0x0025 => "reset: ADC1.CFGR",
        0x0026 => "reset: ADC1.CFGR2",
        0x0027 => "reset: ADC1.DIFSEL",
        0x0028 => "reset: RNG.CR",
        0x0029 => "reset: RNG.SR",
        0x002a => "reset: USB.GHWCFG4",
        0x002b => "reset: MPU.TYPE",
        0x002c => "reset: SCB D-CCSIDR",
        0x002d => "reset: SCB I-CCSIDR",
        0x1001 => "dcache: DMA1 M2M flags",
        0x1002 => "dcache: dirty WB hidden from DMA",
        0x1003 => "dcache: DCCMVAC reveals dirty WB to DMA",
        0x1004 => "dcache: load clean WB line",
        0x1005 => "dcache: stale WB line hides DMA write",
        0x1006 => "dcache: DCIMVAC reveals DMA write",
        0x1007 => "dcache: DCCIMVAC cleans dirty WB to DMA",
        0x1008 => "dcache: DCCIMVAC invalidates for next DMA write",
        0x1009 => "dcache: DCCISW set/way clean reveals dirty WB",
        0x100a => "dcache: WT SRAM1 immediately visible to DMA",
        0x100b => "dcache: CCR.DC disabled cleanly",
        0x2001 => "dma: DMA1 S1 u8 M2M flags",
        0x2002 => "dma: DMA1 S1 u8 word 0",
        0x2003 => "dma: DMA1 S1 u8 tail word",
        0x2004 => "dma: DMA1 S1 NDTR == 0",
        0x2005 => "dma: DMA1 S2 u16 M2M flags",
        0x2006 => "dma: DMA1 S2 u16 word 0",
        0x2007 => "dma: DMA1 S2 u16 word 2",
        0x2008 => "dma: DMA1 S3 u32 M2M flags",
        0x2009 => "dma: DMA1 S3 u32 word 0",
        0x200a => "dma: DMA1 S3 u32 word 3",
        0x200b => "dma: DMA2 S0 PINC=0 fill flags",
        0x200c => "dma: DMA2 S0 fill word 0",
        0x200d => "dma: DMA2 S0 fill word 3",
        0x200e => "dma: DMA2 S1 FIFO 8->32 flags",
        0x200f => "dma: DMA2 S1 FIFO 8->32 word 0",
        0x2010 => "dma: DMA2 S1 FIFO 8->32 word 3",
        0x2011 => "dma: DMA2 S2 FIFO 32->8 flags",
        0x2012 => "dma: DMA2 S2 FIFO 32->8 word 0",
        0x2013 => "dma: DMA2 S2 FIFO 32->8 word 3",
        0x2014 => "dma: DMA2 S3 AXI->SRAM1 flags",
        0x2015 => "dma: DMA2 S3 AXI->SRAM1 word 0",
        0x2016 => "dma: DMA2 S3 AXI->SRAM1 word 1",
        0x3001 => "nvic: SHPR3 nibble mask",
        0x3002 => "nvic: PRIMASK blocks all 4 IRQs",
        0x3003 => "nvic: PRIMASK release log count",
        0x3010..=0x3017 => "nvic: priority order trace",
        0x3020 => "nvic: BASEPRI=0x50 count (only 0x40 runs)",
        0x3021 => "nvic: BASEPRI=0x50 first ISR",
        0x3022 => "nvic: BASEPRI=0 count (0x60 runs)",
        0x3023 => "nvic: BASEPRI=0 second ISR",
        0x3024 => "nvic: BASEPRI_MAX ignores weaker 0x80",
        0x3025 => "nvic: BASEPRI_MAX tightens to 0x20",
        0x3026 => "nvic: BASEPRI_MAX ignores 0x00",
        0x3027 => "nvic: BASEPRI cleared to 0",
        0x3028 => "nvic: FAULTMASK blocks prio 0 IRQ",
        0x3029 => "nvic: FAULTMASK release count",
        0x302a => "nvic: FAULTMASK release ISR",
        0x3030 => "nvic: PRIGROUP=0 nested count",
        0x3031..=0x3034 => "nvic: PRIGROUP=0 nested preemption trace",
        0x3040 => "nvic: PRIGROUP=7 tail-chain count",
        0x3041..=0x3044 => "nvic: PRIGROUP=7 non-preempting trace",
        0x4001 => "fdcan: FDCAN1 DBTP with TDC",
        0x4002 => "fdcan: FDCAN1 TEST.LBCK",
        0x4010 => "fdcan: std 11-bit TXBTO",
        0x4011 => "fdcan: std 11-bit RXF0S fill",
        0x4012 => "fdcan: std 11-bit RX ID",
        0x4013 => "fdcan: std 11-bit RX word 0",
        0x4014 => "fdcan: std 11-bit RX word 1",
        0x4015 => "fdcan: std 11-bit RXF0A drain",
        0x4020 => "fdcan: ext 29-bit FD+BRS TXBTO",
        0x4021 => "fdcan: ext 29-bit RXF1S fill",
        0x4022 => "fdcan: ext 29-bit RX ID",
        0x4023 => "fdcan: ext 29-bit FDF|BRS|DLC",
        0x4024 => "fdcan: ext 29-bit RX word 0",
        0x4025 => "fdcan: ext 29-bit RX word 2",
        0x4030 => "fdcan: dedicated RX buf TXBTO",
        0x4031 => "fdcan: dedicated RX NDAT1",
        0x4032 => "fdcan: dedicated RX IR.DRX",
        0x4033 => "fdcan: dedicated RX buf ID",
        0x4034 => "fdcan: dedicated RX buf word 0",
        0x4035 => "fdcan: dedicated RX NDAT1 W1C",
        0x4040 => "fdcan: 64B FD STRD/LDRD first word",
        0x4041 => "fdcan: 64B FD STRD/LDRD last word",
        0x4050 => "fdcan: FDCAN2 loopback word 0",
        0x4051 => "fdcan: FDCAN2_IT0 IRQ 20 pending",
        0x4052 => "fdcan: FDCAN2_IT0 IRQ 20 cleared",
        0x4054 => "fdcan: FDCAN3 loopback word 0",
        0x4055 => "fdcan: FDCAN3_IT0 IRQ 159 pending",
        0x4056 => "fdcan: FDCAN3_IT0 IRQ 159 cleared",
        0x5001 => "deep: TIM2 halfword PSC",
        0x5002 => "deep: TIM2 32-bit ARR",
        0x5003 => "deep: TIM2 32-bit CCR2",
        0x5004 => "deep: TIM2 UG -> UIF",
        0x5010 => "deep: SYSCFG.CCCSR CSI off",
        0x5011 => "deep: SYSCFG.CCCSR CSI on -> RDY",
        0x5012 => "deep: SYSCFG.UR18",
        0x5020 => "deep: EXTI untriggered SWIER1 ignored",
        0x5021 => "deep: EXTI FTSR1 SWIER1 fires",
        0x5030 => "deep: SPI1 SPE=0 MODF clears MASTER",
        0x5031 => "deep: SPI1 SPE=0 MODF latched",
        0x5032 => "deep: SPI1 SSOE suppresses MODF",
        0x5040 => "deep: USART3 CR3 DEP|DEM",
        0x5041 => "deep: USART3 CR1 FIFOEN|DEAT|DEDT",
        0x5050 => "deep: ADC1 ADCALLIN calibration",
        0x5051 => "deep: ADC1 ADRDY",
        0x5052 => "deep: ADC1 CFGR2",
        0x5053 => "deep: ADC1 DIFSEL",
        0x5060 => "deep: RNG keyed HTCR",
        0x5070 => "deep: USB GHWCFG4",
        0x6001 => "dma-adv: DBM TIM3_UP first TCIF4",
        0x6002 => "dma-adv: DBM CT flipped to M1AR",
        0x6003 => "dma-adv: DBM TIM3.CCR2 after buf0",
        0x6004 => "dma-adv: DBM TIM3_UP second TCIF4",
        0x6005 => "dma-adv: DBM CT flipped back to M0AR",
        0x6006 => "dma-adv: DBM TIM3.CCR2 after buf1",
        0x6010 => "dma-adv: CIRC TIM3_CH2 HTIF5|TCIF5",
        0x6011 => "dma-adv: CIRC TIM3.CCR2 final word",
        0x6012 => "dma-adv: CIRC EN stays 1",
        0x6013 => "dma-adv: CIRC NDTR reloaded to 4",
        0x7001 => "dcache-adv: 1st dirty way stays cached in set 0",
        0x7002 => "dcache-adv: 5th way forces pigeonhole dirty writeback",
        0x7003 => "dcache-adv: sub-word dirty hidden (word 0)",
        0x7004 => "dcache-adv: sub-word dirty hidden (word 1)",
        0x7005 => "dcache-adv: DCCMVAC flushes STRB preserving neighbors",
        0x7006 => "dcache-adv: DCCMVAC flushes STRH preserving neighbors",
        0x7007 => "dcache-adv: DCIMVAC discards dirty line (DMA view)",
        0x7008 => "dcache-adv: DCIMVAC discards dirty line (CPU view)",
        0x7009 => "dcache-adv: MPU SRD subregion 0 remains WB",
        0x700a => "dcache-adv: MPU SRD disabled subregion 1 falls through to NC",
        0x8001 => "fdcan-tim: TX FIFO first frame (slot 0 = 0x300)",
        0x8002 => "fdcan-tim: TX FIFO second frame (slot 1 = 0x100)",
        0x8003 => "fdcan-tim: TX Queue first frame (lowest ID = 0x100)",
        0x8004 => "fdcan-tim: TX Queue second frame (higher ID = 0x300)",
        0x8010 => "fdcan-tim: GFC rejects non-matching std frame",
        0x8011 => "fdcan-tim: XIDAM masked ext ID accepted into FIFO1",
        0x8012 => "fdcan-tim: XIDAM masked ext payload",
        0x8013 => "fdcan-tim: HPMS SFEC=5 sets IR.HPM",
        0x8014 => "fdcan-tim: HPMS MSI=2 BIDX=0 FIDX=0",
        0x8015 => "fdcan-tim: blocking RX FIFO0 fill caps at 2",
        0x8016 => "fdcan-tim: blocking RX FIFO0 overflow sets IR.RF0L",
        0x8020 => "fdcan-tim: TIM1 CC1IF fires",
        0x8021 => "fdcan-tim: TIM1 BDTR.MOE latched",
        0x8022 => "fdcan-tim: TIM5 read16 low/high lanes",
        0x8023 => "fdcan-tim: TIM5 write16 low zeroes high lane",
        0x8024 => "fdcan-tim: TIM5 write16 high zeroes low lane",
        0x8030 => "fdcan-tim: CRC MPEG-2 32-bit",
        0x8031 => "fdcan-tim: CRC IDR preserved across RESET",
        0x8032 => "fdcan-tim: CRC Ethernet/zlib check 0xcbf43926",
        0x8033 => "fdcan-tim: CRC 16-bit CCITT",
        0x8040 => "fdcan-tim: PendSV lazy FP handler ran",
        0x8041 => "fdcan-tim: Thread s0 preserved across PendSV",
        0x8042 => "fdcan-tim: Thread s1 preserved across PendSV",
        0x8043 => "fdcan-tim: Thread s2 preserved across PendSV",
        0x8044 => "fdcan-tim: Thread s3 preserved across PendSV",
        0x9001 => "extra: DMAMUX2.C0CR readback",
        0x9002 => "extra: BDMA ch0 u32 TCIF0",
        0x9003 => "extra: BDMA ch0 u32 GIF|TCIF|HTIF",
        0x9004 => "extra: BDMA ch0 CNDTR == 0",
        0x9005 => "extra: BDMA ch0 u32 word 0",
        0x9006 => "extra: BDMA ch0 u32 word 3",
        0x9007 => "extra: BDMA ch1 u16 GIF|TCIF|HTIF",
        0x9008 => "extra: BDMA ch1 u16 word 0",
        0x9009 => "extra: BDMA ch1 u16 word 2",
        0x9010 => "extra: ADC3 reset CR (DEEPPWD)",
        0x9011 => "extra: ADC3 reset CFGR (JQDIS)",
        0x9012 => "extra: ADC3 ADCAL completes",
        0x9013 => "extra: ADC3 ADEN -> ADRDY",
        0x9014 => "extra: ADC3 SQR1 readback",
        0x9020 => "extra: WWDG1 reload CR=0x7f",
        0x9021 => "extra: WWDG1 CFR=0x7f",
        0x9022 => "extra: WWDG1 cleared SR=0",
        0x9023 => "extra: WWDG1 CFR prescaler & window",
        0x9024 => "extra: WWDG1 free-running counter fires EWIF with WDGA=0",
        0x9030 => "extra: RTC BKP0R write/readback",
        0x9031 => "extra: RTC BKP31R write/readback",
        0xa001 => "can-wire: FDCAN1 classic TXBTO",
        0xa002 => "can-wire: FDCAN2 classic RXF0S",
        0xa003 => "can-wire: FDCAN2 classic ID 0x123",
        0xa004 => "can-wire: FDCAN2 classic word 0",
        0xa005 => "can-wire: FDCAN2 classic word 1",
        0xa006 => "can-wire: FDCAN2 reverse TXBTO",
        0xa007 => "can-wire: FDCAN1 reverse RXF0S",
        0xa008 => "can-wire: FDCAN1 reverse ID 0x246",
        0xa009 => "can-wire: FDCAN1 reverse word 0",
        0xa00a => "can-wire: FDCAN1 ECR clean after classic",
        0xa010 => "can-wire: FDCAN1 29-bit 64B FD+BRS TXBTO",
        0xa011 => "can-wire: FDCAN2 29-bit 64B FD+BRS RXF0S",
        0xa012 => "can-wire: FDCAN2 29-bit XTD ID",
        0xa013 => "can-wire: FDCAN2 FDF|BRS|DLC=15",
        0xa014 => "can-wire: FDCAN2 64B word 0",
        0xa015 => "can-wire: FDCAN2 64B word 15",
        0xa016 => "can-wire: FDCAN1 ECR clean after FD+BRS",
        0xa020 => "can-wire: arbitration FDCAN1 TXBTO",
        0xa021 => "can-wire: arbitration FDCAN2 TXBTO",
        0xa022 => "can-wire: arbitration FDCAN1 RXF0S",
        0xa023 => "can-wire: arbitration FDCAN2 RXF0S",
        0xa024 => "can-wire: arbitration winner 0x150 on FDCAN1",
        0xa025 => "can-wire: arbitration blocker 0x050 on FDCAN2",
        0xa026 => "can-wire: arbitration runner-up 0x250 on FDCAN2",
        0xa030 => "can-wire: Error-Passive missing-ACK PSR.EP",
        0xa031 => "can-wire: Error-Passive missing-ACK PSR.BO",
        0xa032 => "can-wire: Error-Passive missing-ACK ECR.TEC=128",
        0xa033 => "can-wire: Error-Passive stale TXBRP pending",
        0xa034 => "can-wire: post-EP-purge fresh TXBTO",
        0xa035 => "can-wire: post-EP-purge FDCAN2 RXF0S",
        0xa036 => "can-wire: post-EP-purge fresh ID 0x112 (no stale 0x111)",
        0xa037 => "can-wire: post-EP-purge fresh word 0",
        0xa040 => "can-wire: physical Bus-Off PSR.BO=1",
        0xa041 => "can-wire: physical Bus-Off CCCR.INIT=1",
        0xa042 => "can-wire: physical Bus-Off IR.BO=1",
        0xa043 => "can-wire: post-BO 128x11 recessive PSR.BO=0",
        0xa044 => "can-wire: post-BO fresh TXBTO",
        0xa045 => "can-wire: post-BO FDCAN2 RXF0S",
        0xa046 => "can-wire: post-BO fresh ID 0x121 (no stale 0x120)",
        0xa047 => "can-wire: post-BO fresh word 0",
        0xb001 => "errata: ES0491 2.21.3 SPI1 SR.TXP while SPE=0",
        0xb002 => "errata: ES0491 2.21.3 SPI1 TXP pends NVIC IRQ 35 while SPE=0",
        0xb003 => "errata: ES0491 2.21.3 SPI1 NVIC IRQ 35 clears after TXPIE=0",
        0xb004 => "errata: ES0491 2.21.4 SPI1 CFG1.CRCSIZE reset=7",
        0xb010 => "errata: ES0491 2.22.3 FDCAN1 CCCR.DAR=1",
        0xb011 => "errata: ES0491 2.22.3 FDCAN1 TXBRP armed",
        0xb012 => "errata: ES0491 2.22.3 FDCAN1 TXBCR sets TXBCF",
        0xb013 => "errata: ES0491 2.22.3 FDCAN1 TXBCR clears TXBRP",
        0xb014 => "errata: ES0491 2.22.3 FDCAN1 TXBCIE raises IR.TCF",
        0xb015 => "errata: ES0491 2.22.2 FDCAN1 mixed dedicated+FIFO RX[0] ID",
        0xb016 => "errata: ES0491 2.22.2 FDCAN1 mixed dedicated+FIFO RX[1] ID",
        0xb017 => "errata: ES0491 2.22.2 FDCAN1 mixed dedicated+FIFO RX[2] ID",
        0xb018 => "errata: ES0491 2.22.3 FDCAN1 TXBCF == 0 before TXBCR",
        0xb019 => "errata: ES0491 2.22.3 FDCAN1 IR.TCF == 0 before TXBCR",
        0xb01a => "errata: FDCAN1 pure MON ignores TXBAR (TXBRP == 0)",
        0xb020 => "errata: ES0491 2.19.4 USART3 CR2.ABREN readback",
        0xb021 => "errata: ES0491 2.19.5 USART3 CR3.ONEBIT readback",
        0xb022 => "errata: ES0491 2.19.4 USART3 CR1 UE|RE|TE",
        0xb030 => "errata: ES0491 2.1.1 MPU region 6 External RAM base",
        0xb031 => "errata: ES0491 2.1.1 MPU region 6 Strongly-Ordered XN RASR",
        0xb032 => "errata: ES0491 2.1.1 MPU region 7 External RAM base",
        0xb033 => "errata: ES0491 2.1.1 MPU region 7 Strongly-Ordered XN RASR",
        0xb040 => "errata: CRS.CR reset 0x2000",
        0xb041 => "errata: CRS.CFGR reset 0x2022_bb7f",
        0xb042 => "errata: CRS.CR AUTOTRIMEN|CEN readback",
        0xb043 => "errata: CRS.CFGR write while CEN=0 readback",
        0xb049 => "errata: CRS.CFGR write ignored while CEN=1",
        0xb044 => "errata: DBGMCU.APB4FZ1 IWDG1 freeze bit",
        0xb045 => "errata: OCTOSPIM.CR reset 0",
        0xb046 => "errata: OCTOSPIM.P1CR reset 0x0301_0111",
        0xb047 => "errata: OCTOSPIM.P2CR reset 0x0705_0333",
        0xb048 => "errata: OCTOSPIM.CR MUXEN readback",
        _ => "unknown",
    }
}
