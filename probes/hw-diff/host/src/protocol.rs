//! Wire protocol shared between `hw-diff` host and bare-metal STM32H723 guest.

pub const MAILBOX: u32 = 0x2000_0000;
pub const PAYLOAD: u32 = 0x2000_0100;
pub const SCRATCH_MEM: u32 = 0x2001_0000;

pub const MAGIC: u32 = 0x4857_4431; // "HWD1"
pub const BUILD_ID: u32 = 0x0001_0001;

#[allow(dead_code)]
pub const CMD_PING: u32 = 1;
pub const CMD_ISA_BATCH: u32 = 2;
pub const CMD_PERIPH_SUITE: u32 = 3;
#[allow(dead_code)]
pub const CMD_MEM_SCRIPT: u32 = 4;

pub const ISA_CASE_SIZE: usize = 320;
pub const MAX_ISA_CASES: usize = 64;

pub const SUITE_RESET: u32 = 1 << 0;
pub const SUITE_DCACHE: u32 = 1 << 1;
pub const SUITE_DMA: u32 = 1 << 2;
pub const SUITE_NVIC: u32 = 1 << 3;
pub const SUITE_FDCAN: u32 = 1 << 4;
pub const SUITE_DEEP: u32 = 1 << 5;
pub const SUITE_ALL: u32 = 0x3f;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IsaCase {
    pub code: [u8; 32],
    pub code_len: u32,
    pub fault_status: u32,
    pub fault_cfsr: u32,
    pub apsr: u32,
    pub fpscr: u32,
    pub regs: [u32; 13],
    pub fpu: [u32; 32],
    pub mem: [u8; 64],
    pub basepri: u32,
    pub faultmask: u32,
}

impl Default for IsaCase {
    fn default() -> Self {
        Self {
            code: [0; 32],
            code_len: 0,
            fault_status: 0,
            fault_cfsr: 0,
            apsr: 0,
            fpscr: 0,
            regs: [0; 13],
            fpu: [0; 32],
            mem: [0; 64],
            basepri: 0,
            faultmask: 0,
        }
    }
}

impl IsaCase {
    pub fn to_bytes(&self) -> [u8; ISA_CASE_SIZE] {
        let mut out = [0u8; ISA_CASE_SIZE];
        out[0..32].copy_from_slice(&self.code);
        out[32..36].copy_from_slice(&self.code_len.to_le_bytes());
        out[36..40].copy_from_slice(&self.fault_status.to_le_bytes());
        out[40..44].copy_from_slice(&self.fault_cfsr.to_le_bytes());
        out[44..48].copy_from_slice(&self.apsr.to_le_bytes());
        out[48..52].copy_from_slice(&self.fpscr.to_le_bytes());
        for (i, &r) in self.regs.iter().enumerate() {
            out[52 + 4 * i..56 + 4 * i].copy_from_slice(&r.to_le_bytes());
        }
        for (i, &s) in self.fpu.iter().enumerate() {
            out[104 + 4 * i..108 + 4 * i].copy_from_slice(&s.to_le_bytes());
        }
        out[232..296].copy_from_slice(&self.mem);
        out[296..300].copy_from_slice(&self.basepri.to_le_bytes());
        out[300..304].copy_from_slice(&self.faultmask.to_le_bytes());
        out
    }

    pub fn from_bytes(b: &[u8]) -> Self {
        let u = |off: usize| u32::from_le_bytes(b[off..off + 4].try_into().unwrap());
        let mut c = Self::default();
        c.code.copy_from_slice(&b[0..32]);
        c.code_len = u(32);
        c.fault_status = u(36);
        c.fault_cfsr = u(40);
        c.apsr = u(44);
        c.fpscr = u(48);
        for (i, reg) in c.regs.iter_mut().enumerate() {
            *reg = u(52 + 4 * i);
        }
        for (i, fp) in c.fpu.iter_mut().enumerate() {
            *fp = u(104 + 4 * i);
        }
        c.mem.copy_from_slice(&b[232..296]);
        c.basepri = u(296);
        c.faultmask = u(300);
        c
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
        _ => "unknown",
    }
}
