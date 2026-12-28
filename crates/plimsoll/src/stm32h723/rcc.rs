//! RM0468 Rev 3 §§6.8, 8.4–5 and 8.7. Integer PLLs and synchronous ready flags.

use super::{PwmTimerKind, RegisterError};

const HSI: u32 = 1;
const CSI: u32 = 1 << 7;
const HSI48: u32 = 1 << 12;
const HSE: u32 = 1 << 16;
const PLL1: u32 = 1 << 24;
const PLLS: u32 = 0x1500_0000;
const HSIDIV: u32 = 0x18;
const HSEBYP: u32 = 1 << 18;
const RTCAPBEN: u32 = 1 << 16;
const DBP: u32 = 1 << 8;
const LSEON: u32 = 1;
const LSERDY: u32 = 1 << 1;
const LSEBYP: u32 = 1 << 2;
const LSECSSON: u32 = 1 << 5;
const LSECSSD: u32 = 1 << 6;
const RTCSEL: u32 = 3 << 8;
const RTCEN: u32 = 1 << 15;
const BDRST: u32 = 1 << 16;
// RM0468 Rev 3 §8.7.49, Table 72. The reset value enables every implemented gate.
const AHB1LPEN: u32 = 0x0603_8023;

// In register order, AHB3, AHB1, AHB2, AHB4, APB3, APB1L, APB1H, APB2, APB4.
// Exclude CPU reset and crypto blocks absent on STM32H723.
const RESET_MASKS: [u32; 9] = [
    0x0029_5011,
    0x0200_8023,
    0x0003_0241,
    0x0328_06ff,
    8,
    0xeaff_c3ff,
    0x0300_0136,
    0x4057_30f3,
    0x0420_deaa,
];
const ENABLE_MASKS: [u32; 9] = [
    RESET_MASKS[0],
    0x0603_8023,
    0x6003_0241,
    0x1328_06ff,
    0x48,
    RESET_MASKS[5],
    RESET_MASKS[6],
    RESET_MASKS[7],
    RESET_MASKS[8] | RTCAPBEN,
];

/// System reset sources in RM0468 Rev 3 Table 52.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ResetCause {
    /// External NRST assertion.
    Pin,
    /// Cortex-M7 SYSRESETREQ.
    Software,
    /// IWDG1 reset.
    IndependentWatchdog,
    /// WWDG1 reset.
    WindowWatchdog,
    /// Brownout reset.
    Brownout,
}

/// RCC and PWR startup registers. Offsets are relative to RCC, with PWR at 0x400.
///
/// Supply an external oscillator frequency in Hz. Oscillator startup, PLL lock,
/// voltage changes and clock switches finish synchronously. Frequencies are integer
/// Hz rounded down. The caller applies peripheral gates and resets to other models.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rcc {
    hse_hz: u32,
    cr: u32,
    cfgr: u32,
    domain: [u32; 3],
    pll_source: u32,
    pll_config: u32,
    dividers: [u32; 3],
    kernel: [u32; 4],
    bdcr: u32,
    csr: u32,
    reset: [u32; 9],
    enable: [u32; 9],
    ahb1lpenr: u32,
    rsr: u32,
    pwr_cr1: u32,
    pwr_cr3: u32,
    d3cr: u32,
    manual_ready: bool,
}

impl Rcc {
    /// Start on the ready 64 MHz HSI. Pass zero for an absent HSE.
    pub fn new(hse_hz: u32) -> Self {
        let mut enable = [0; 9];
        enable[8] = RTCAPBEN;
        Self {
            hse_hz,
            cr: 5,
            cfgr: 0,
            domain: [0; 3],
            pll_source: 0x0202_0200,
            pll_config: 0x01ff_0000,
            dividers: [0x0101_0280; 3],
            kernel: [0; 4],
            bdcr: 0,
            csr: 0,
            reset: [0; 9],
            enable,
            ahb1lpenr: AHB1LPEN,
            rsr: 0x00fa_0000,
            pwr_cr1: 0xf000_c000,
            pwr_cr3: 0x46,
            d3cr: 0x4000,
            manual_ready: false,
        }
    }

    /// Control whether oscillator, PLL and VOS ready flags assert synchronously on write
    /// (`false`, default) or wait for [`Self::complete_ready`] (`true`) to test polling loops.
    pub fn set_manual_ready(&mut self, manual: bool) {
        self.manual_ready = manual;
    }

    /// Assert ready flags for all currently enabled oscillators, PLLs and voltage scale.
    pub fn complete_ready(&mut self) {
        let enabled = self.cr & (PLLS | HSE | HSI48 | CSI | HSI);
        let ready = ((enabled & (PLLS | HSE | HSI48 | CSI)) << 1) | ((enabled & HSI) << 2);
        self.cr = (self.cr & !0x2a02_2104) | ready;
        if self.bdcr & LSEON != 0 {
            self.bdcr |= LSERDY;
        }
        if self.pwr_cr3 & 7 == 2 {
            self.d3cr |= 0x2000;
        }
    }

    /// Active voltage scaling level (`0` = VOS0, `1` = VOS1, `2` = VOS2, `3` = VOS3; RM0468 §6.8.6).
    pub fn vos_level(&self) -> u8 {
        match (self.d3cr >> 14) & 3 {
            0 => 0,
            3 => 1,
            2 => 2,
            _ => 3,
        }
    }

    /// Verify `FLASH_ACR.{LATENCY, WRHIGHFREQ}` against current `HCLK` (`AXI`) frequency and
    /// voltage scale per STM32H723 RM0468 Rev 3 Table 16 (§4.3.8, p. 161).
    ///
    /// # Errors
    /// Returns [`RegisterError::State`] if `HCLK` exceeds the active VOS ceiling or if `LATENCY`
    /// (`[3:0]`) or `WRHIGHFREQ` (`[5:4]`) is below the required minimum.
    pub fn check_flash_acr(&self, flash_acr: u32) -> Result<(), RegisterError> {
        let hclk = self.hclk_hz();
        let latency = flash_acr & 0xf;
        let wrhighfreq = (flash_acr >> 4) & 3;
        let (max_hz, req_lat, req_wr) = match self.vos_level() {
            0 => {
                let (l, w) = if hclk <= 70_000_000 {
                    (0, 0)
                } else if hclk <= 140_000_000 {
                    (1, 1)
                } else if hclk <= 210_000_000 {
                    (2, 2)
                } else {
                    (3, 3)
                };
                (275_000_000u64, l, w)
            }
            1 => {
                let (l, w) = if hclk <= 67_000_000 {
                    (0, 0)
                } else if hclk <= 133_000_000 {
                    (1, 1)
                } else {
                    (2, 2)
                };
                (200_000_000u64, l, w)
            }
            2 => {
                let (l, w) = if hclk <= 50_000_000 {
                    (0, 0)
                } else if hclk <= 100_000_000 {
                    (1, 1)
                } else {
                    (2, 2)
                };
                (150_000_000u64, l, w)
            }
            _ => {
                let (l, w) = if hclk <= 35_000_000 {
                    (0, 0)
                } else if hclk <= 70_000_000 {
                    (1, 1)
                } else {
                    (2, 2)
                };
                (85_000_000u64, l, w)
            }
        };
        if hclk > max_hz || latency < req_lat || wrhighfreq < req_wr {
            return Err(RegisterError::State);
        }
        Ok(())
    }

    /// Verify `PLLCFGR.{PLLxRGE, PLLxVCOSEL}` against input reference and VCO frequencies for
    /// PLL `index` (`0` = PLL1, `1` = PLL2, `2` = PLL3; RM0468 Rev 3 §8.7.11, DS13313 Table 42).
    ///
    /// # Errors
    /// Returns [`RegisterError::Configuration`] if `index >= 3`, `DIVM == 0`, the reference clock
    /// lies outside `PLLxRGE`, or the VCO frequency lies outside `PLLxVCOSEL`.
    pub fn check_pll_bounds(&self, index: usize) -> Result<(), RegisterError> {
        if index >= 3 {
            return Err(RegisterError::Configuration);
        }
        let div_m = self.div_m(index);
        if div_m == 0 {
            return Err(RegisterError::Configuration);
        }
        let osc = self.oscillator_hz(self.pll_source & 3);
        let ref_hz = osc / u64::from(div_m);
        let rge = (self.pll_config >> (2 + 4 * index)) & 3;
        let (rge_min, rge_max) = match rge {
            0 => (1_000_000, 2_000_000),
            1 => (2_000_000, 4_000_000),
            2 => (4_000_000, 8_000_000),
            _ => (8_000_000, 16_000_000),
        };
        if !(rge_min..=rge_max).contains(&ref_hz) {
            return Err(RegisterError::Configuration);
        }
        let n = (self.dividers[index] & 511) + 1;
        let vco_hz = osc * u64::from(n) / u64::from(div_m);
        let medium = (self.pll_config >> (1 + 4 * index)) & 1 != 0;
        let (vco_min, vco_max) = if medium {
            (150_000_000, 420_000_000)
        } else {
            (192_000_000, 836_000_000)
        };
        if !(vco_min..=vco_max).contains(&vco_hz) {
            return Err(RegisterError::Configuration);
        }
        Ok(())
    }

    /// Restore system defaults and accumulate reset flags. CR3 and BDCR survive system reset.
    pub fn warm_reset(&mut self, cause: ResetCause) {
        let flags = match cause {
            ResetCause::Pin => 0,
            ResetCause::Software => 1 << 24,
            ResetCause::IndependentWatchdog => 1 << 26,
            ResetCause::WindowWatchdog => 1 << 28,
            ResetCause::Brownout => 1 << 21,
        };
        *self = Self {
            rsr: self.rsr | 0x0042_0000 | flags,
            pwr_cr3: self.pwr_cr3,
            bdcr: self.bdcr,
            d3cr: 0x4000 | (self.d3cr & 0x2000),
            ..Self::new(self.hse_hz)
        };
    }

    /// Backup-domain control and ready flags, including the asserted BDRST level.
    pub fn bdcr(&self) -> u32 {
        self.bdcr
    }

    /// Whether the CSI clock has reached readiness.
    pub fn csi_running(&self) -> bool {
        self.cr & (CSI << 1) != 0
    }

    pub(super) fn rtc_clock_enabled(&self) -> bool {
        self.enable[8] & RTCAPBEN != 0
    }

    pub(super) fn backup_writable(&self) -> bool {
        self.pwr_cr1 & DBP != 0
    }

    fn canonical(offset: u32) -> Result<u32, RegisterError> {
        if !offset.is_multiple_of(4) {
            return Err(RegisterError::Access);
        }
        Ok(if (0x130..=0x154).contains(&offset) || offset == 0x160 {
            offset - 0x60
        } else {
            offset
        })
    }

    /// Read one aligned RCC or PWR word. Reject unimplemented addresses.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        let offset = Self::canonical(offset)?;
        Ok(match offset {
            0 => self.cr,
            0x10 => self.cfgr,
            0x18..=0x20 => self.domain[((offset - 0x18) / 4) as usize],
            0x28 => self.pll_source,
            0x2c => self.pll_config,
            0x30 | 0x38 | 0x40 => self.dividers[((offset - 0x30) / 8) as usize],
            0x4c..=0x58 => self.kernel[((offset - 0x4c) / 4) as usize],
            0x70 => self.bdcr,
            0x74 => self.csr,
            0x7c..=0x9c => self.reset[((offset - 0x7c) / 4) as usize],
            0xd0 => self.rsr,
            0xd4..=0xf4 => self.enable[((offset - 0xd4) / 4) as usize],
            0x100 => self.ahb1lpenr,
            0x400 => self.pwr_cr1,
            0x404 | 0x418 => self.d3cr,
            0x40c => self.pwr_cr3,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Read a halfword of PWR, RCC_BDCR, RCC_CSR or either RCC_RSR alias.
    pub fn read16(&self, offset: u32) -> Result<u16, RegisterError> {
        if offset & 1 != 0
            || !matches!(
                offset & !2,
                0x70 | 0x74 | 0xd0 | 0x130 | 0x400 | 0x404 | 0x40c | 0x418
            )
        {
            return Err(RegisterError::Access);
        }
        Ok((self.read32(offset & !2)? >> ((offset & 2) * 8)) as u16)
    }

    /// Write a halfword at a supported [Self::read16] address except read-only CSR1.
    pub fn write16(&mut self, offset: u32, value: u16) -> Result<(), RegisterError> {
        self.read16(offset)?;
        let shift = (offset & 2) * 8;
        let old = self.read32(offset & !2)?;
        let merged = (old & !(0xffff << shift)) | (u32::from(value) << shift);
        if offset == 0x40e {
            return self.power_supply(merged, false);
        }
        self.write32(offset & !2, merged)
    }

    /// Write one word. Reject reserved settings and unavailable clocks before mutation.
    /// Enabled PLLs retain their PLLCKSELR fields even on writes to other dividers.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let offset = Self::canonical(offset)?;
        match offset {
            0 => self.source_control(value)?,
            0x10 => {
                check(value, 0x80ff)?;
                let sw = value & 7;
                if sw > 3 {
                    return Err(RegisterError::Configuration);
                }
                if self.source_hz(sw) == 0 || (sw != self.cfgr & 3 && self.pwr_cr3 & 7 != 2) {
                    return Err(RegisterError::State);
                }
                self.cfgr = (value & !0x38) | (sw << 3);
            }
            0x18..=0x20 => {
                let i = ((offset - 0x18) / 4) as usize;
                check(value, [0xf7f, 0x770, 0x70][i])?;
                self.domain[i] = value;
            }
            0x28 => {
                check(value, 0x03f3_f3f3)?;
                let mut locked = 0;
                for i in 0..3 {
                    if self.pll_on(i) {
                        locked |= 3 | (63 << (4 + 8 * i));
                    }
                }
                self.pll_source = self.pll_source & locked | value & !locked;
            }
            0x2c => {
                check(value, 0x01ff_0eee)?;
                for i in 0..3 {
                    let fields = (15 << (4 * i)) | (7 << (16 + 3 * i));
                    if self.pll_on(i) && (value ^ self.pll_config) & fields != 0 {
                        return Err(RegisterError::State);
                    }
                }
                self.pll_config = value;
            }
            0x30 | 0x38 | 0x40 => {
                let i = ((offset - 0x30) / 8) as usize;
                check(value, 0x7f7f_ffff)?;
                let p = ((value >> 9) & 127) + 1;
                if value & 511 < 3 || (i == 0 && p > 1 && !p.is_multiple_of(2)) {
                    return Err(RegisterError::Configuration);
                }
                if self.pll_on(i) {
                    return Err(RegisterError::State);
                }
                self.dividers[i] = value;
            }
            0x4c..=0x58 => {
                let i = ((offset - 0x4c) / 4) as usize;
                kernel_selection(i, value)?;
                self.kernel[i] = value;
            }
            0x70 => self.backup_control(value)?,
            0x74 => {
                check(value, 3)?;
                self.csr = (value & 1) * 3;
            }
            0x7c..=0x9c => {
                let i = ((offset - 0x7c) / 4) as usize;
                check(value, RESET_MASKS[i])?;
                self.reset[i] = value;
            }
            0xd0 => {
                check(value, 0x55fb_0000)?;
                if value & (1 << 16) != 0 {
                    self.rsr = 0;
                }
            }
            0xd4..=0xf4 => {
                let i = ((offset - 0xd4) / 4) as usize;
                check(value, ENABLE_MASKS[i])?;
                self.enable[i] = value;
            }
            0x100 => {
                check(value, AHB1LPEN)?;
                self.ahb1lpenr = value;
            }
            0x400 => {
                check(value, 0xf007_c3f1)?;
                if !matches!(value >> 28, 0 | 15) || value & 0xc000 == 0 {
                    return Err(RegisterError::Configuration);
                }
                self.pwr_cr1 = value | 0xf000_0000;
            }
            0x40c => self.power_supply(value, true)?,
            0x418 => {
                check(value, 0xe000)?;
                if self.pwr_cr3 & 7 != 2 {
                    return Err(RegisterError::State);
                }
                let ready = if self.manual_ready { 0 } else { 0x2000 };
                self.d3cr = (value & 0xc000) | ready;
            }
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    // RM0468 Rev 3 §§8.4.6, 8.7.25. LSE startup follows the oscillator-ready policy.
    fn backup_control(&mut self, value: u32) -> Result<(), RegisterError> {
        check(value, BDRST | RTCEN | RTCSEL | 0x7f)?;
        if !self.backup_writable() {
            return Err(RegisterError::State);
        }
        if value & BDRST != 0 {
            self.bdcr = BDRST;
            return Ok(());
        }
        let old = self.bdcr;
        if (old & RTCSEL != 0 && (old ^ value) & RTCSEL != 0)
            || (old & (LSEON | LSERDY) != 0 && (old ^ value) & LSEBYP != 0)
            || (old & LSECSSON != 0 && value & (LSEON | LSECSSON) != LSEON | LSECSSON)
            || (value & LSECSSON != 0
                && (old & (LSEON | LSERDY) != LSEON | LSERDY || old & RTCSEL == 0))
        {
            return Err(RegisterError::State);
        }
        let ready = value & LSEON != 0 && (!self.manual_ready || old & LSERDY != 0);
        self.bdcr = (value & !(LSECSSD | LSERDY)) | (u32::from(ready) * LSERDY);
        Ok(())
    }

    fn power_supply(&mut self, value: u32, low: bool) -> Result<(), RegisterError> {
        check(value, 0x0700_0347)?;
        let mut supply = self.pwr_cr3 & 0xff;
        if low && supply == 0x46 {
            if value & 7 != 2 {
                return Err(RegisterError::Configuration);
            }
            supply = 0x42;
            self.d3cr |= 0x2000;
        }
        self.pwr_cr3 = supply | (value & 0x0300_0300) | ((value & (1 << 24)) << 2);
        Ok(())
    }

    fn pll_on(&self, i: usize) -> bool {
        self.cr & (PLL1 << (2 * i)) != 0
    }

    fn div_m(&self, i: usize) -> u32 {
        self.pll_source >> (4 + 8 * i) & 63
    }

    fn source_control(&mut self, value: u32) -> Result<(), RegisterError> {
        check(value, 0x3f07_f3bf)?;
        let mut next = value & (PLLS | HSEBYP | HSE | HSI48 | CSI | HSI | HSIDIV | 0x202);
        if self.cr & HSE != 0 && (self.cr ^ next) & HSEBYP != 0 {
            return Err(RegisterError::State);
        }
        // The selected system source cannot be switched off through CR.
        next |= [HSI, CSI, HSE, PLL1][(self.cfgr & 3) as usize];
        if next & HSE != 0 && self.hse_hz == 0 {
            return Err(RegisterError::State);
        }
        let source = self.pll_source & 3;
        if self.cr & PLLS != 0 && source == 0 {
            next = (next & !HSIDIV) | (self.cr & HSIDIV);
        }
        if (next ^ self.cr) & HSIDIV != 0 && self.cfgr & 3 == 0 && self.pwr_cr3 & 7 != 2 {
            return Err(RegisterError::State);
        }
        if next & PLLS != 0 {
            let input = [HSI, CSI, HSE, 0][source as usize];
            if self.cr & input == 0 || next & input == 0 {
                return Err(RegisterError::State);
            }
            for i in 0..3 {
                if next & (PLL1 << (2 * i)) != 0 && self.div_m(i) == 0 {
                    return Err(RegisterError::State);
                }
            }
        }
        let ready = if self.manual_ready {
            // Preserve ready bits only for sources that were already ready and stay enabled.
            let enabled_ready = ((next & (PLLS | HSE | HSI48 | CSI)) << 1) | ((next & HSI) << 2);
            self.cr & enabled_ready
        } else {
            ((next & (PLLS | HSE | HSI48 | CSI)) << 1) | ((next & HSI) << 2)
        };
        let divided = (next ^ self.cr) & HSIDIV != 0 || self.cr & 32 != 0;
        self.cr = next | ready | (u32::from(divided) << 5);
        Ok(())
    }

    fn oscillator_hz(&self, source: u32) -> u64 {
        match source {
            0 if self.cr & (HSI | 4) == (HSI | 4) => 64_000_000 >> ((self.cr >> 3) & 3),
            1 if self.cr & (CSI | (CSI << 1)) == (CSI | (CSI << 1)) => 4_000_000,
            2 if self.cr & (HSE | (HSE << 1)) == (HSE | (HSE << 1)) => self.hse_hz.into(),
            _ => 0,
        }
    }

    fn pll_hz(&self, i: usize, q: bool) -> u64 {
        let output = 1 << (16 + 3 * i + usize::from(q));
        let ready = (PLL1 << (2 * i + 1)) & self.cr != 0;
        if !self.pll_on(i) || !ready || self.pll_config & output == 0 {
            return 0;
        }
        let div = self.dividers[i];
        let n = (div & 511) + 1;
        let post = ((div >> if q { 16 } else { 9 }) & 127) + 1;
        self.oscillator_hz(self.pll_source & 3) * u64::from(n) / u64::from(self.div_m(i) * post)
    }

    fn source_hz(&self, source: u32) -> u64 {
        if source == 3 {
            self.pll_hz(0, false)
        } else {
            self.oscillator_hz(source)
        }
    }

    /// Selected system frequency before D1CPRE.
    pub fn sysclk_hz(&self) -> u64 {
        self.source_hz(self.cfgr & 3)
    }

    /// AHB frequency after D1CPRE and HPRE.
    pub fn hclk_hz(&self) -> u64 {
        let div = |code: u32| {
            [1u64, 1, 1, 1, 1, 1, 1, 1, 2, 4, 8, 16, 64, 128, 256, 512][(code & 15) as usize]
        };
        self.sysclk_hz() / div(self.domain[0] >> 8) / div(self.domain[0])
    }

    fn apb_div(&self, shift: u32) -> u64 {
        [1, 1, 1, 1, 2, 4, 8, 16][((self.domain[1] >> shift) & 7) as usize]
    }

    /// APB1 bus frequency.
    pub fn pclk1_hz(&self) -> u64 {
        self.hclk_hz() / self.apb_div(4)
    }

    /// APB2 bus frequency.
    pub fn pclk2_hz(&self) -> u64 {
        self.hclk_hz() / self.apb_div(8)
    }

    /// Timer kernel frequency before gating and PSC, per Table 53.
    pub fn tim_ker_hz(&self, kind: PwmTimerKind) -> u64 {
        let div = self.apb_div(if kind == PwmTimerKind::Tim1 { 8 } else { 4 });
        let multiplier = if self.cfgr & 0x8000 == 0 { 2 } else { 4 };
        self.hclk_hz() / (div / multiplier).max(1)
    }

    /// FDCAN kernel frequency before gating. Zero indicates an unavailable source.
    pub fn fdcan_ker_hz(&self) -> u64 {
        match self.kernel[1] >> 28 & 3 {
            0 => self.oscillator_hz(2),
            1 => self.pll_hz(0, true),
            2 => self.pll_hz(1, true),
            _ => unreachable!(),
        }
    }

    /// USB kernel frequency before gating. Zero indicates no clock.
    pub fn usb_ker_hz(&self) -> u64 {
        match self.kernel[2] >> 20 & 3 {
            1 => self.pll_hz(0, true),
            2 => self.pll_hz(2, true),
            3 if self.cr & HSI48 != 0 => 48_000_000,
            _ => 0,
        }
    }
}

fn check(value: u32, mask: u32) -> Result<(), RegisterError> {
    if value & !mask != 0 {
        Err(RegisterError::Configuration)
    } else {
        Ok(())
    }
}

// RM0468 §§8.7.18–21. Each tuple gives shift, field mask and last valid selection.
fn kernel_selection(i: usize, value: u32) -> Result<(), RegisterError> {
    let (mask, fields): (u32, &[(u32, u32, u32)]) = match i {
        0 => (0x3001_0033, &[(28, 3, 2)]),
        1 => (
            0xb137_7007,
            &[(28, 3, 2), (16, 7, 5), (12, 7, 4), (0, 7, 4)],
        ),
        2 => (0x70f0_333f, &[(28, 7, 5), (22, 3, 2), (3, 7, 5), (0, 7, 5)]),
        3 => (
            0x77e3_ff07,
            &[
                (28, 7, 6),
                (24, 7, 5),
                (21, 7, 5),
                (16, 3, 2),
                (13, 7, 5),
                (10, 7, 5),
                (0, 7, 5),
            ],
        ),
        _ => unreachable!(),
    };
    check(value, mask)?;
    if fields
        .iter()
        .any(|&(shift, bits, max)| value >> shift & bits > max)
    {
        return Err(RegisterError::Configuration);
    }
    Ok(())
}
