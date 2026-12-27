//! RM0468 Rev 3 Tables 7 and 140. DS13313 Rev 5 §§3.3, Tables 7–8.
#![forbid(unsafe_code)]

use keel_thumb_interp::{Bus, Cpu, Fault};
use plimsoll::stm32h723::{Exception, I2cTarget, PwmTimer, PwmTimerKind, RegisterError, Stm32h723};

const FLASH: u32 = 0x0800_0000;
const RAM: u32 = 0x2000_0000;
const MARKER: u32 = RAM + 0x3f00;
const SPI: u32 = 0x4001_3000;
const I2C: u32 = 0x4000_5400;
const ADC: u32 = 0x4002_2000;
const TIM1: u32 = 0x4001_0000;
const TIM3: u32 = 0x4000_0400;
const IWDG: u32 = 0x5800_4800;
const USB: u32 = 0x4004_0000;
const REJECTED_FLUSH: u32 = 99;
const IMAGES: [&[u8]; 2] = [
    include_bytes!("peripherals-s.bin"),
    include_bytes!("peripherals-3.bin"),
];

// The trace uses W/R for address phases and '.' for STOP. All other bytes are payload.
#[derive(Default)]
struct Target {
    nack_address: bool,
    nack_data: bool,
    next: u8,
    trace: Vec<u8>,
}

impl I2cTarget for Target {
    fn start(&mut self, address: u8, read: bool) -> bool {
        assert_eq!(address, 0x35);
        self.trace.push(if read { b'R' } else { b'W' });
        !std::mem::take(&mut self.nack_address)
    }

    fn write(&mut self, byte: u8) -> bool {
        self.trace.push(byte);
        !std::mem::take(&mut self.nack_data)
    }

    fn read(&mut self) -> u8 {
        self.next += 1;
        self.trace.push(self.next);
        self.next
    }

    fn stop(&mut self) {
        self.trace.push(b'.');
    }
}

struct Board<'a> {
    flash: &'a [u8],
    ram: [u8; 0x8000],
    soc: Stm32h723<Target>,
    marker: Option<u32>,
    writes: Vec<(u32, u32)>,
    raw_spi: bool,
    adcallin: u32,
    polls: usize,
    irqs: Vec<u16>,
    in_status_reads: usize,
}

fn word(data: &[u8]) -> u32 {
    u32::from_le_bytes(data[..4].try_into().unwrap())
}

impl Bus for Board<'_> {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), Fault> {
        if let Some(bytes) = self.flash.get(addr.wrapping_sub(FLASH) as usize..) {
            dst.copy_from_slice(&bytes[..dst.len()]);
        } else if let Some(bytes) = self.ram.get(addr.wrapping_sub(RAM) as usize..) {
            dst.copy_from_slice(&bytes[..dst.len()]);
        } else {
            let value = match dst.len() {
                1 => self.soc.read8(addr).map(u32::from),
                2 => self.soc.read16(addr).map(u32::from),
                // Zero-only fixture. No other unmapped register may read as zero.
                4 if matches!(
                    addr,
                    0x5802_4500 // RCC_AHB1LPENR
                    | 0x4004_0050 // GHWCFG4, unused for the internal FS PHY
                    | 0x5802_4470 // RCC_BDCR, LSE and RTC off
                    | 0x5800_0748 // SYSCFG_UR18
                    | 0x4002_20c0 // ADC_DIFSEL
                    | 0x4002_2010 // ADC_CFGR2
                ) =>
                {
                    assert_eq!(self.soc.read32(addr), Err(RegisterError::Access));
                    Ok(0)
                }
                4 if addr == SPI + 0x14 => {
                    self.soc.advance_us(8);
                    self.soc.read32(addr)
                }
                4 if addr == SPI && !self.raw_spi => self.soc.read32(addr).map(|v| v & !0x1000),
                4 if addr == ADC + 8 => self.soc.read32(addr).map(|v| v | self.adcallin),
                4 => self.soc.read32(addr),
                _ => return Err(Fault::Read(addr)),
            }
            .unwrap_or_else(|e| panic!("read {addr:#x} width {}: {e}", dst.len()));
            if addr == I2C + 0x18 {
                self.polls += 1;
            }
            if addr == USB + 0x928 {
                self.in_status_reads += 1;
            }
            dst.copy_from_slice(&value.to_le_bytes()[..dst.len()]);
        }
        Ok(())
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), Fault> {
        if let Some(bytes) = self.ram.get_mut(addr.wrapping_sub(RAM) as usize..) {
            bytes[..src.len()].copy_from_slice(src);
            if addr == MARKER {
                self.marker = Some(word(src));
            }
            return Ok(());
        }
        if src.len() > 4 {
            return Err(Fault::Write(addr));
        }
        let mut buf = [0; 4];
        buf[..src.len()].copy_from_slice(src);
        let value = u32::from_le_bytes(buf);
        self.writes.push((addr, value));
        match src.len() {
            1 => self.soc.write8(addr, value as u8),
            2 => self.soc.write16(addr, value as u16),
            4 if matches!(addr, 0x5802_4470 | 0x5802_4500 | 0x4002_20c0 | 0x4002_2010)
                && value == 0 =>
            {
                assert_eq!(self.soc.write32(addr, value), Err(RegisterError::Access));
                Ok(())
            }
            4 if addr == ADC + 8 => {
                // Preserve the guest's linearity request without modeling calibration factors.
                self.adcallin = value & (1 << 16);
                if self.adcallin != 0 {
                    assert_eq!(
                        self.soc.write32(addr, value),
                        Err(RegisterError::Configuration)
                    );
                }
                self.soc.write32(addr, value & !(1 << 16))
            }
            // The model tests SSI low without considering active-high SSIOP.
            4 if addr == SPI && !self.raw_spi => {
                assert_eq!(value & 0x1000, 0);
                assert_eq!(self.reg(SPI + 12) & 0x1400_0000, 0x1400_0000);
                self.soc.write32(addr, value | 0x1000)
            }
            // Require the strict diagnostic before continuing with selected bits ignored.
            4 if addr == SPI + 0x18 && value == u32::MAX => {
                assert_eq!(
                    self.soc.write32(addr, value),
                    Err(RegisterError::Configuration)
                );
                self.soc.write32(addr, 0xff8)
            }
            4 if addr == USB + 0x14 && value == u32::MAX => {
                assert_eq!(
                    self.soc.write32(addr, value),
                    Err(RegisterError::Configuration)
                );
                self.soc.write32(addr, value & !0x0003_0300)
            }
            4 if matches!(addr, 0x4004_0910 | 0x4004_0930) && value & (1 << 29) != 0 => {
                assert_eq!(
                    self.soc.write32(addr, value),
                    Err(RegisterError::Configuration)
                );
                self.soc.write32(addr, value & !(1 << 29))
            }
            // Assume that only the redundant STOP after a PE reset has no effect.
            4 if addr == I2C + 4 && value == 0x4000 && self.reg(I2C + 0x18) == 1 => {
                assert_eq!(self.soc.write32(addr, value), Err(RegisterError::State));
                assert!(
                    self.writes
                        .ends_with(&[(I2C, 0), (I2C, 1), (I2C + 4, 0x4000)])
                );
                Ok(())
            }
            4 if addr == USB + 0x10 && value == 0x60 && self.reg(USB + 0x920) & (1 << 31) != 0 => {
                assert_eq!(self.soc.write32(addr, value), Err(RegisterError::State));
                // Terminal diagnostic. Never resume this guest after the rejected flush.
                self.marker = Some(REJECTED_FLUSH);
                Ok(())
            }
            4 => self.soc.write32(addr, value),
            _ => return Err(Fault::Write(addr)),
        }
        .unwrap_or_else(|e| panic!("write {addr:#x} width {} = {value:#x}: {e}", src.len()));
        Ok(())
    }
}

impl<'a> Board<'a> {
    fn boot(flash: &'a [u8], case: u8) -> (Self, Cpu) {
        let mut b = Self {
            flash,
            ram: [0; 0x8000],
            soc: Stm32h723::with_peers(0, Target::default(), [|x| !x; 3]),
            marker: None,
            writes: Vec::new(),
            raw_spi: false,
            adcallin: 0,
            polls: 0,
            irqs: Vec::new(),
            in_status_reads: 0,
        };
        let start = (word(&flash[0x3f4..]) - FLASH) as usize;
        let len = word(&flash[0x3f8..]) as usize;
        assert_eq!(start + len, flash.len());
        b.ram[..len].copy_from_slice(&flash[start..]);
        b.ram[0x3f04] = case;
        let mut cpu = Cpu::new(word(&flash[4..])).unwrap();
        assert_eq!(word(flash), RAM + 0x8000);
        cpu.set_sp(word(flash)).unwrap();
        (b, cpu)
    }

    fn reg(&mut self, addr: u32) -> u32 {
        self.soc.read32(addr).unwrap()
    }

    fn step(&mut self, cpu: &mut Cpu) -> Option<u32> {
        let mask = cpu.interrupts_masked();
        if let Some(source) = self.soc.select(mask) {
            let Exception::External(irq @ (6 | 77)) = source else {
                panic!("{source:?}")
            };
            let pc = word(&self.flash[usize::from(source.number()) * 4..]);
            assert!(cpu.preempt_irq(irq, pc, self).unwrap());
            self.soc.nvic.accept(source, mask).unwrap();
            self.irqs.push(irq);
        }
        let pc = cpu.pc();
        let code = &self.flash[(pc - FLASH) as usize..];
        let stop = cpu
            .step_with_bus(code, self)
            .unwrap_or_else(|e| panic!("{pc:#x}: {e}"));
        if let Some(old) = self.soc.nvic.active()
            && old.number() != cpu.ipsr()
        {
            self.soc.nvic.complete(old).unwrap();
        }
        assert_eq!(
            cpu.ipsr(),
            self.soc.nvic.active().map_or(0, Exception::number)
        );
        if let Some(stop) = stop {
            if stop == 255 {
                let line = word(&self.ram[0x3f08..]);
                let file = (word(&self.ram[0x3f0c..]) - FLASH) as usize;
                let len = word(&self.ram[0x3f10..]) as usize;
                panic!(
                    "guest panic {}:{line}",
                    std::str::from_utf8(&self.flash[file..file + len]).unwrap()
                )
            }
            assert_eq!(stop, 42);
            return Some(42);
        }
        self.marker.take()
    }

    fn wait_for(&mut self, cpu: &mut Cpu, mut condition: impl FnMut(&Self) -> bool) {
        for _ in 0..65536 {
            assert_eq!(self.step(cpu), None);
            if condition(self) {
                return;
            }
        }
        panic!("condition budget at {:#x}", cpu.pc());
    }

    fn until(&mut self, cpu: &mut Cpu, expected: u32) {
        for _ in 0..65536 {
            if let Some(event) = self.step(cpu) {
                assert_eq!(event, expected, "pc {:#x}", cpu.pc());
                return;
            }
        }
        panic!(
            "budget at {:#x}, last write {:x?}",
            cpu.pc(),
            self.writes.last()
        )
    }
}

#[test]
fn spi_reports_mode_fault_and_keeps_overrun_after_a_long_write() {
    for flash in IMAGES {
        let (mut b, mut cpu) = Board::boot(flash, 0);
        // Keep the actual CR1/CFG2 pair for the first boot, including the fault.
        b.raw_spi = true;
        b.until(&mut cpu, 2);
        assert!(b.writes.contains(&(SPI + 12, 0xb440_0000)));
        assert_eq!(b.writes.last(), Some(&(SPI, 1)));
        assert_eq!(b.reg(SPI + 12), 0xb400_0000);
        assert_eq!(b.reg(SPI + 0x14) & 0x200, 0x200);
        assert!(b.writes.contains(&(SPI + 0x18, u32::MAX)));
        for (case, simplex) in [(0, false), (1, false), (2, false), (3, false), (3, true)] {
            let (mut b, mut cpu) = Board::boot(flash, case);
            b.until(&mut cpu, 2);
            assert_eq!(b.reg(SPI + 12), 0xb440_0000);
            assert_eq!(b.reg(SPI + 8), 0x5007_0007);
            assert!(b.soc.gpio.is_routed(0, 5, 5));
            assert!(b.soc.gpio.is_routed(0, 7, 5));
            assert_eq!(b.soc.gpio.is_routed(0, 6, 5), case != 3);
            if simplex {
                // The TX-only constructor still selected full duplex. Change COMM while disabled.
                b.wait_for(&mut cpu, |b| b.writes.last() == Some(&(SPI, 0)));
                b.soc.write32(SPI + 12, 0xb442_0000).unwrap();
            }
            if case == 1 {
                b.wait_for(&mut cpu, |b| b.writes.last() == Some(&(SPI, 0x201)));
                b.soc.write32(SPI, 1).unwrap();
                assert_eq!(b.reg(SPI + 0x14) & 0x200, 0x200);
            }
            if case == 2 {
                b.until(&mut cpu, 3);
                assert_eq!(b.reg(SPI + 0x14) & 0x41, 0x41);
            }
            b.until(&mut cpu, 42);
            if case == 1 {
                assert_eq!(b.reg(SPI + 0x14) & 0x200, 0x200);
            }
            if case == 2 {
                assert_eq!(b.reg(SPI + 0x14) & 0x40, 0x40);
            }
            if case == 3 {
                assert_eq!(
                    b.reg(SPI + 0x14) & 0x1041,
                    if simplex { 0x1000 } else { 0x1041 }
                );
                assert_eq!(
                    b.writes
                        .iter()
                        .filter(|&&(addr, _)| addr == SPI + 0x20)
                        .copied()
                        .collect::<Vec<_>>(),
                    [(SPI + 0x20, 0xac); 20]
                );
            }
        }
    }
}

#[test]
fn i2c_clears_faults_and_retries_with_independent_and_repeated_starts() {
    for flash in IMAGES {
        for (case, late) in [
            (4, false),
            (5, false),
            (5, true),
            (6, false),
            (7, false),
            (6, true),
            (7, true),
        ] {
            let (mut b, mut cpu) = Board::boot(flash, case);
            b.until(&mut cpu, 2);
            assert!(b.soc.gpio.is_routed(1, 6, 4));
            assert!(b.soc.gpio.is_routed(1, 7, 4));
            b.soc.i2c.target_mut().nack_address = case == 5 && !late;
            b.soc.i2c.target_mut().nack_data = case == 5 && late;
            if case >= 6 {
                b.wait_for(&mut cpu, |b| {
                    b.soc.i2c.target().trace.len() == if late { 3 } else { 1 }
                });
                if case == 6 {
                    b.soc.i2c.inject_bus_error()
                } else {
                    b.soc.i2c.inject_arbitration_lost()
                }
            }
            b.until(&mut cpu, 3);
            assert_eq!(b.reg(I2C + 0x18), 1);
            if case == 5 {
                assert!(b.writes.contains(&(I2C + 0x1c, 16)));
                assert!(b.writes.contains(&(I2C + 0x1c, 32)));
            }
            if case >= 6 {
                let flag = if case == 6 { 256 } else { 512 };
                let mut recovery = vec![(I2C + 0x1c, flag), (I2C, 0), (I2C, 1)];
                if !late {
                    recovery.push((I2C + 4, 0x4000));
                }
                assert!(b.writes.ends_with(&recovery));
            }
            let trace = std::mem::take(&mut b.soc.i2c.target_mut().trace);
            let expected: &[u8] = match (case, late) {
                (5, true) => b"W\x40.",
                (4, _) | (_, true) => b"W\x40\x41.",
                _ => b"W.",
            };
            assert_eq!(trace, expected);
            b.until(&mut cpu, 42);
            assert_eq!(b.soc.i2c.target().trace, b"W\x42.R\x01\x02.W\x43R\x03\x04.");
        }
    }
}

#[test]
fn i2c_waits_for_sda_and_scl_release() {
    for flash in IMAGES {
        for stretch in [false, true] {
            let (mut b, mut cpu) = Board::boot(flash, 4);
            b.until(&mut cpu, 2);
            b.soc.i2c.set_bus_busy(!stretch);
            b.soc.i2c.set_clock_stretch(stretch);
            b.wait_for(&mut cpu, |b| b.polls == 128);
            assert_eq!(b.reg(I2C + 0x18), 0x8001);
            let before = b.writes.len();
            b.wait_for(&mut cpu, |b| b.polls == 256);
            assert_eq!(b.writes.len(), before);
            assert_eq!(
                b.soc.i2c.target().trace,
                if stretch { &b"W"[..] } else { b"" }
            );
            b.soc.i2c.set_bus_busy(false);
            b.soc.i2c.set_clock_stretch(false);
            b.until(&mut cpu, 3);
            assert_eq!(b.soc.i2c.target().trace, b"W\x40\x41.");
            b.until(&mut cpu, 42);
        }
    }
}

#[test]
fn adc_reads_two_channels() {
    for flash in IMAGES {
        let (mut b, mut cpu) = Board::boot(flash, 8);
        b.until(&mut cpu, 2);
        let stages: Vec<_> = b
            .writes
            .iter()
            .filter(|&&(a, _)| a == ADC + 8)
            .map(|&(_, v)| v & 0xb001_0001)
            .collect();
        assert_eq!(
            stages,
            [
                0x2000_0000,
                0x1000_0000,
                0x1001_0000,
                0x9001_0000,
                0x1001_0001
            ]
        );
        assert_eq!(b.reg(ADC + 8) & 0xb000_0001, 0x1000_0001);
        assert_eq!(b.reg(ADC + 0x1c), 0);
        b.soc.adc.set_channel(16, 0x1234).unwrap();
        b.soc.adc.set_channel(15, 0xabcd).unwrap();
        for (channel, marker) in [(16, 3), (15, 42)] {
            b.writes.clear();
            b.wait_for(&mut cpu, |b| {
                b.writes
                    .last()
                    .is_some_and(|&(a, v)| a == ADC + 8 && v & 4 != 0)
            });
            assert_eq!(b.reg(ADC + 0x30), channel << 6);
            let selected = if channel == 16 {
                1 << 16
            } else {
                (1 << 16) | (1 << 15)
            };
            assert_eq!(b.reg(ADC + 0x1c), selected);
            assert_eq!(b.reg(ADC) & 12, 0);
            b.soc.adc.complete_conversion().unwrap();
            assert_eq!(b.reg(ADC) & 12, 12);
            b.until(&mut cpu, marker);
            assert_eq!(b.reg(ADC) & 12, 8);
        }
    }
}

#[test]
fn tim1_and_tim3_drive_quarter_and_three_quarter_duty() {
    for flash in IMAGES {
        let (mut b, mut cpu) = Board::boot(flash, 9);
        b.until(&mut cpu, 42);
        assert_eq!(b.reg(TIM1 + 0x44) & 0x8000, 0x8000);
        assert!(b.soc.gpio.is_routed(0, 8, 1));
        assert!(b.soc.gpio.is_routed(0, 6, 2));
        for (base, kind, high) in [
            (TIM1, PwmTimerKind::Tim1, 16000),
            (TIM3, PwmTimerKind::Tim3, 48000),
        ] {
            // The SoC exposes CNT but keeps channel_output private. Mirror accepted writes.
            assert_eq!(b.soc.rcc().tim_ker_hz(kind), 64_000_000);
            let mut timer = PwmTimer::new(kind);
            for &(addr, value) in &b.writes {
                if (base..base + 0x48).contains(&addr) {
                    timer.write32(addr - base, value).unwrap();
                }
            }
            assert_eq!(b.reg(base + 0x34), high);
            assert_eq!(b.reg(base + 0x28), 0);
            assert_eq!(b.reg(base + 0x2c), 63_999);
            b.soc.advance_us(1000);
            timer.advance_clocks(64_000);
            assert_eq!(b.reg(base + 0x24), 0);
            b.soc.advance_us(high / 64 - 1);
            assert_eq!(b.reg(base + 0x24), high - 64);
            b.soc.advance_us(1);
            assert_eq!(b.reg(base + 0x24), high);
            assert_ne!(b.reg(base + 0x10) & 2, 0);
            b.soc.advance_us(1000 - high / 64);
            assert_eq!(b.reg(base + 0x24), 0);
            let out = timer.channel_output(1).unwrap();
            assert!(out.enabled);
            assert_eq!(out.period_clocks, 64000);
            assert_eq!(out.high_clocks, u64::from(high));
            assert!(out.active_level);
            timer.advance_clocks(high - 1);
            assert!(timer.channel_output(1).unwrap().active_level);
            timer.advance_clocks(1);
            assert!(!timer.channel_output(1).unwrap().active_level);
            timer.advance_clocks(64000 - high);
            assert!(timer.channel_output(1).unwrap().active_level);
        }
    }
}

#[test]
fn exti_acknowledges_and_masks() {
    for flash in IMAGES {
        let (mut b, mut cpu) = Board::boot(flash, 10);
        b.until(&mut cpu, 1);
        b.soc.set_external(1, 0, Some(true)).unwrap();
        assert_eq!(b.reg(0x5800_0088), 1);
        b.until(&mut cpu, 2);
        assert_eq!(b.reg(0x5800_0088), 0);
        assert_eq!(b.reg(0x5800_0080) & 1, 0);
        assert_eq!(b.reg(0x5800_0000) & 1, 1);
        for level in [false, true] {
            b.soc.set_external(1, 0, Some(level)).unwrap();
            assert_eq!(b.reg(0x5800_0088), 0);
            assert_eq!(b.soc.select(false), None);
        }
        b.until(&mut cpu, 1);
        b.soc.set_external(1, 0, Some(false)).unwrap();
        b.until(&mut cpu, 42);
        assert_eq!(b.reg(0x5800_0088), 0);
        assert_eq!(b.irqs, [6, 6]);
    }
}

#[test]
fn watchdog_expires_after_last_pet() {
    for flash in IMAGES {
        // START loads the reset count. The programmed reload first applies at pet().
        let (mut first, mut cpu) = Board::boot(flash, 11);
        first.until(&mut cpu, 2);
        assert!(!first.soc.advance_lsi_cycles(32_767));
        assert!(first.soc.advance_lsi_cycles(1));

        let (mut b, mut cpu) = Board::boot(flash, 11);
        b.until(&mut cpu, 2);
        assert!(b.writes.ends_with(&[
            (IWDG, 0x5555),
            (IWDG + 4, 1),
            (IWDG + 8, 3999),
            (IWDG, 0xcccc)
        ]));
        assert_eq!(b.reg(IWDG + 4), 1);
        assert_eq!(b.reg(IWDG + 8), 3999);
        assert!(!b.soc.advance_lsi_cycles(32_767));
        b.until(&mut cpu, 3);
        assert!(!b.soc.advance_lsi_cycles(31999));
        b.until(&mut cpu, 42);
        assert!(!b.soc.advance_lsi_cycles(31999));
        assert!(b.writes.ends_with(&[(IWDG, 0xaaaa), (IWDG, 0xaaaa)]));
        assert_eq!(b.reg(0x5802_44d0) & (1 << 26), 0);
        assert!(b.soc.advance_lsi_cycles(1));
        assert_ne!(b.reg(0x5802_44d0) & (1 << 26), 0);
        assert_eq!(b.reg(IWDG + 8), 4095);
    }
}

#[test]
fn usb_disables_active_in_but_flushes_an_active_fifo_on_repeated_enable() {
    for flash in IMAGES {
        for case in [12, 13] {
            let (mut b, mut cpu) = Board::boot(flash, case);
            b.until(&mut cpu, 1);
            assert_eq!(b.soc.rcc().usb_ker_hz(), 48_000_000);
            assert!(b.writes.contains(&(USB + 0x14, u32::MAX)));
            b.soc.usb.bus_reset().unwrap();
            b.until(&mut cpu, 1);
            assert_eq!(b.reg(USB + 0x14) & 0x3000, 0);
            // USBRST and ENUMDNE arrive together. Restoring the mask exposes ENUMDNE again.
            assert_eq!(b.irqs, [77, 77]);
            b.soc
                .usb
                .deliver_setup([0x80, 6, 0, 1, 0, 0, 8, 0])
                .unwrap();
            b.until(&mut cpu, 1);
            assert_eq!(b.soc.usb.take_in(0).unwrap(), [18, 1, 0, 2, 0, 0, 0, 64]);
            b.soc.usb.deliver_out(0, &[]).unwrap();
            b.until(&mut cpu, 1);
            b.soc.usb.deliver_setup([0, 5, 7, 0, 0, 0, 0, 0]).unwrap();
            b.until(&mut cpu, 1);
            assert_eq!(b.soc.usb.device_address(), 7);
            assert!(b.soc.usb.take_in(0).unwrap().is_empty());
            b.soc.usb.deliver_setup([0, 9, 1, 0, 0, 0, 0, 0]).unwrap();
            b.until(&mut cpu, 1);
            assert!(b.soc.usb.take_in(0).unwrap().is_empty());
            b.soc.usb.deliver_out(1, b"hello").unwrap();
            b.until(&mut cpu, 2);
            // The driver rewrites size and clears NAK without setting EPENA again.
            assert_eq!(b.reg(USB + 0xb30), 0x80040);
            assert_eq!(b.reg(USB + 0xb20) & 0x8002_8000, 0x8000);
            assert_eq!(
                b.soc.usb.deliver_out(1, b"again"),
                Err(RegisterError::State)
            );
            assert_eq!(b.soc.usb.take_in(1).unwrap(), b"hello");
            b.until(&mut cpu, 3);
            assert_ne!(b.reg(USB + 0x920) & (1 << 31), 0);
            assert_eq!(b.reg(USB + 0x938), 14);
            assert!(b.writes.contains(&(USB + 0x910, 0x2008_0008)));
            assert!(b.writes.contains(&(USB + 0x930, 0x2008_0006)));
            b.writes.clear();
            b.in_status_reads = 0;
            b.until(&mut cpu, if case == 12 { 42 } else { REJECTED_FLUSH });
            assert_eq!(b.in_status_reads, 0);
            assert_eq!(b.writes.last(), Some(&(USB + 0x10, 0x60)));
            assert_eq!(b.writes[0].0, USB + 0x920);
            if case == 12 {
                assert_eq!(b.writes[0].1 & 0x4800_0000, 0x4800_0000);
                assert_eq!(b.reg(USB + 0x920) & 0x8000_8000, 0);
                assert_eq!(b.reg(USB + 0x928) & 0x42, 0x42);
                assert_eq!(b.reg(USB + 0x938), 16);
                assert_eq!(b.soc.usb.take_in(1), None);
            } else {
                assert_eq!(b.writes[0].1 & 0x4800_0000, 0x0800_0000);
                assert_ne!(b.reg(USB + 0x920) & (1 << 31), 0);
                assert_eq!(b.reg(USB + 0x938), 14);
            }
        }
    }
}
