//! Multi-instance STM32H723 peripherals and an absolute-address bus.
//! RM0468 Rev 3 Tables 7, 53, 118, 140 and §§8.5–7. PM0253 Rev 6 §§4.2–4.

mod dcache;
mod dma_dual;
mod fdcan_bank;
mod gpio_banks;
mod serial_bank;
mod system;

pub use dcache::{CacheMemory, CachePolicy, CacheStats, DataCache, policy_for};
pub use dma_dual::{DmaController, DmaMemory};
pub use fdcan_bank::{CanBus, CanId, FdcanBank, FdcanCluster, WireFrame};
pub use gpio_banks::{GpioBanks, PinLevel};
pub use serial_bank::SerialBank;
pub use system::{
    CacheHazard, Crs, Dbgmcu, FlashCtrl, Mpu, MpuAccess, OctoSpim, Region, Rng, Scb, SystemBlock,
};

use super::{
    Adc1, CanFrame, CanLevel, CrcUnit, Exception, Exti, FdcanRecovery, I2c, I2cTarget, Iwdg, Nvic,
    OctoSpi, PwmOutput, PwmTimer, PwmTimerKind, Rcc, RegisterError, ResetCause, RtcBackup, RxEvent,
    Spi, SysTick, Tim2, UsbOtgHs,
};
use RegisterError::{Access, State};
use serial_bank::PORTS;
type Exchange = fn(u8) -> u8;
const RCC: u32 = 0x5802_4400;
const CRC: u32 = 0x5802_4c00;
const GPIO: u32 = 0x5802_0000;
const EXTI: u32 = 0x5800_0000;
const MUX: u32 = 0x4002_0800;
const CAN: u32 = 0x4000_a000;
const USB: u32 = 0x4004_0000;
const OSPI: u32 = 0x5200_5000;
const TIM2: u32 = 0x4000_0000;
const ADC: u32 = 0x4002_2000;
const I2C: u32 = 0x4000_5400;
const SPI: [u32; 3] = [0x4001_3000, 0x4000_3800, 0x4000_3c00];
const PWM: [(u32, PwmTimerKind); 4] = [
    (0x4001_0000, PwmTimerKind::Tim1),
    (0x4000_0400, PwmTimerKind::Tim3),
    (0x4000_0c00, PwmTimerKind::Tim5),
    (0x4000_1800, PwmTimerKind::Tim12),
];

/// Unpopulated I2C bus. Every address is NACKed.
#[derive(Clone, Debug, Default)]
pub struct NoTarget;
impl I2cTarget for NoTarget {
    fn start(&mut self, _: u8, _: bool) -> bool {
        false
    }

    fn read(&mut self) -> u8 {
        255
    }

    fn write(&mut self, _: u8) -> bool {
        false
    }

    fn stop(&mut self) {}
}

#[derive(Clone, Copy)]
enum Device {
    Rcc,
    Gpio,
    Exti,
    Dma,
    Serial,
    Fdcan,
    Spi(usize),
    I2c,
    Ospi,
    Usb,
    Tim2,
    Pwm(usize),
    Iwdg,
    Adc,
    Rtc,
    Crc,
    System,
    Nvic,
    SysTick,
}

/// Return the RCC enable register offset and bit index governing `base`, if clock-gated.
/// Each enable register is 0x58 bytes after its matching RCC peripheral reset register.
pub fn peripheral_gate(base: u32) -> Option<(u32, u32)> {
    gate(base)
}

// Each enable register is 0x58 bytes after its matching reset register.
fn gate(base: u32) -> Option<(u32, u32)> {
    Some(match base {
        GPIO..=0x5802_1fff => (0xe0, (base - GPIO) / 1024),
        CRC => (0xe0, 19),
        0x5800_0400 => (0xf4, 1),
        CAN..=0x4000_d7ff => (0xec, 8),
        USB..=0x4007_ffff => (0xd8, 25),
        I2C => (0xe8, 21),
        OSPI => (0xd4, 14),
        ADC => (0xd8, 5),
        0x4001_3000 => (0xf0, 12),
        0x4000_3800 => (0xe8, 14),
        0x4000_3c00 => (0xe8, 15),
        TIM2 => (0xe8, 0),
        0x4001_0000 => (0xf0, 0),
        0x4000_0400 => (0xe8, 1),
        0x4000_0c00 => (0xe8, 3),
        0x4000_1800 => (0xe8, 6),
        0x4802_1800 => (0xdc, 6),
        0x4000_8400 => (0xec, 1),
        0x5200_b400 => (0xd4, 21),
        _ => {
            let p = PORTS.iter().find(|p| p.base == base)?;
            (p.enr, p.bit)
        }
    })
}

/// Bus with explicit peripheral events, CPU time, watchdog cycles and DMA grants.
/// Use the bus methods for gated accesses. Direct model inputs require a subsequent
/// [Self::refresh_interrupts] before observing the NVIC.
#[derive(Clone, Debug)]
pub struct Stm32h723<T = NoTarget> {
    rcc: Rcc,
    hse_hz: u32,
    /// Digital pad drivers and EXTI.
    pub gpio: GpioBanks,
    /// Processor interrupt selection and exception entry/return.
    pub nvic: Nvic,
    systick: SysTick,
    /// DMA register state and explicit external requests.
    pub dma: DmaController,
    /// Serial input and output observations.
    pub serial: SerialBank,
    /// CAN frame and bit observations.
    pub fdcan: FdcanBank,
    spi: [Spi<Exchange>; 3],
    peers: [fn(u8) -> u8; 3],
    /// Target-side I2C input and observations.
    pub i2c: I2c<T>,
    /// External OCTOSPI transactions.
    pub octospi: OctoSpi,
    /// USB host stimulus.
    pub usb: UsbOtgHs,
    tim2: Tim2,
    pwm: [PwmTimer; 4],
    iwdg: Iwdg,
    /// ADC channel stimulus and explicit conversion completion.
    pub adc: Adc1,
    /// Backup domain retained across system reset.
    pub rtc: RtcBackup,
    /// Hardware CRC unit at 0x5802_4c00.
    pub crc: CrcUnit,
    /// MPU queries, debug controls and core fault injection.
    pub system: SystemBlock,
    /// Debugger halt input for the independent watchdog.
    pub halted: bool,
    timer_requests: [u64; 2],
    // CPU, SysTick divider, TIM2, four PWM timers, SPI1–3 and OCTOSPI1.
    phases: [u64; 11],
}

impl Default for Stm32h723 {
    fn default() -> Self {
        Self::new(0)
    }
}

impl Stm32h723 {
    /// Reset with the supplied HSE frequency in Hz, an empty I2C bus and high MISO lines.
    pub fn new(hse_hz: u32) -> Self {
        Self::with_peers(hse_hz, NoTarget, [|_| 255; 3])
    }
}
impl<T: I2cTarget + Default> Stm32h723<T> {
    /// Attach a target and SPI1/2/3 exchange functions. Peers survive warm reset.
    pub fn with_peers(hse_hz: u32, target: T, peers: [fn(u8) -> u8; 3]) -> Self {
        let mut dma = DmaController::default();
        dma.clock(0, 0);
        Self {
            rcc: Rcc::new(hse_hz),
            hse_hz,
            gpio: Default::default(),
            nvic: Default::default(),
            systick: Default::default(),
            dma,
            serial: Default::default(),
            fdcan: Default::default(),
            spi: peers.map(Spi::new),
            peers,
            i2c: I2c::new(target),
            octospi: Default::default(),
            usb: Default::default(),
            tim2: Default::default(),
            pwm: PWM.map(|(_, kind)| PwmTimer::new(kind)),
            iwdg: Default::default(),
            adc: Default::default(),
            rtc: Default::default(),
            crc: Default::default(),
            system: Default::default(),
            halted: false,
            timer_requests: [0; 2],
            phases: [0; 11],
        }
    }

    /// Inspect clock rates and reset flags without bypassing peripheral resets.
    pub fn rcc(&self) -> &Rcc {
        &self.rcc
    }

    /// Reset the core and ordinary peripherals. Preserve backup data, debug settings,
    /// board peers, external pad drivers and accumulated RCC flags.
    pub fn warm_reset(&mut self, cause: ResetCause) {
        let mut next = Self::with_peers(
            self.hse_hz,
            core::mem::take(self.i2c.target_mut()),
            self.peers,
        );
        self.rcc.warm_reset(cause);
        next.rcc = self.rcc;
        next.rtc = self.rtc;
        next.system.dbgmcu = self.system.dbgmcu.clone();
        next.halted = self.halted;
        next.gpio.copy_external(&self.gpio);
        *self = next;
    }

    fn active(&self, base: u32) -> bool {
        gate(base).is_none_or(|(enr, bit)| {
            let en = self.rcc.read32(enr).expect("valid enable offset");
            let reset = self.rcc.read32(enr - 0x58).expect("valid reset offset");
            en & !reset & (1 << bit) != 0
        })
    }

    fn decode(&self, addr: u32) -> Result<(Device, u32), RegisterError> {
        let base = addr & !1023;
        if !self.active(base) {
            return Err(State);
        }
        let device = match base {
            RCC | 0x5802_4800 => return Ok((Device::Rcc, addr - RCC)),
            GPIO..=0x5802_1fff => Device::Gpio,
            EXTI | 0x5800_0400 => return Ok((Device::Exti, addr - EXTI)),
            0x4002_0000..=MUX => Device::Dma,
            CAN..=0x4000_d7ff => Device::Fdcan,
            I2C => Device::I2c,
            OSPI => Device::Ospi,
            USB..=0x4007_ffff => return Ok((Device::Usb, addr - USB)),
            TIM2 => Device::Tim2,
            0x5800_4800 => Device::Iwdg,
            ADC => Device::Adc,
            0x5800_4000 => Device::Rtc,
            CRC => Device::Crc,
            _ if serial_bank::index(base).is_ok() => Device::Serial,
            _ if let Some(i) = SPI.iter().position(|&b| b == base) => Device::Spi(i),
            _ if let Some(i) = PWM.iter().position(|&(b, _)| b == base) => Device::Pwm(i),
            _ => match addr {
                0xe000_e010..=0xe000_e01f => Device::SysTick,
                0xe000_e100..=0xe000_e4a3
                | 0xe000_ed04
                | 0xe000_ed18..=0xe000_ed23
                | 0xe000_ef00 => Device::Nvic,
                _ => Device::System,
            },
        };
        Ok((device, addr - base))
    }

    fn apply_rcc(&mut self, off: u32, value: u32) {
        self.gpio.exti.set_csi_running(self.rcc.csi_running());
        self.dma.clock(
            self.rcc.read32(0xd8).expect("AHB1ENR"),
            self.rcc.read32(0x80).expect("AHB1RSTR"),
        );
        if off == 0x70 && self.rcc.bdcr() & (1 << 16) != 0 {
            self.rtc = Default::default();
        }
        if !(0x7c..=0x9c).contains(&off) {
            return;
        }
        let reset = |base| {
            gate(base).is_some_and(|(enr, bit)| off + 0x58 == enr && value & (1 << bit) != 0)
        };
        if off == 0x88 {
            self.gpio.reset(value)
        }
        if reset(CRC) {
            self.crc = Default::default();
        }
        if reset(0x5800_0400) {
            self.gpio.exti.reset_syscfg();
        }
        for (i, p) in PORTS.iter().enumerate() {
            if reset(p.base) {
                self.serial.reset(i)
            }
        }
        if reset(CAN) {
            self.fdcan = Default::default();
        }
        for (i, base) in SPI.into_iter().enumerate() {
            if reset(base) {
                self.spi[i] = Spi::new(self.peers[i]);
                self.phases[7 + i] = 0;
            }
        }
        if reset(I2C) {
            self.i2c = I2c::new(core::mem::take(self.i2c.target_mut()));
        }
        if reset(OSPI) {
            self.octospi = Default::default();
            self.phases[10] = 0;
        }
        if reset(USB) {
            self.usb = Default::default();
        }
        if reset(TIM2) {
            self.tim2 = Default::default();
            self.phases[2] = 0;
        }
        for (i, (base, kind)) in PWM.into_iter().enumerate() {
            if reset(base) {
                self.pwm[i] = PwmTimer::new(kind);
                self.phases[i + 3] = 0;
                if i == 1 {
                    self.timer_requests = [0; 2]
                }
            }
        }
        if reset(ADC) {
            self.adc = Default::default();
        }
        if reset(0x4802_1800) {
            self.system.rng = Default::default();
        }
        if reset(0x4000_8400) {
            self.system.crs = Default::default();
        }
        if reset(0x5200_b400) {
            self.system.octospim = Default::default();
        }
    }

    /// Read a word. Unaligned, unsupported and gated accesses fail.
    pub fn read32(&mut self, addr: u32) -> Result<u32, RegisterError> {
        if !addr.is_multiple_of(4) {
            return Err(Access);
        }
        let (dev, off) = self.decode(addr)?;
        let v = match dev {
            Device::Rcc => self.rcc.read32(off),
            Device::Gpio => self.gpio.read32(addr),
            Device::Exti => self.gpio.exti.read32(off),
            Device::Dma => self.dma.read32(addr),
            Device::Serial => self.serial.read32(addr),
            Device::Fdcan => self.fdcan.read32(addr),
            Device::Spi(i) => self.spi[i].read32(off),
            Device::I2c => self.i2c.read32(off),
            Device::Ospi => self.octospi.read32(off),
            Device::Usb => self.usb.read32(off),
            Device::Tim2 => self.tim2.read32(off),
            Device::Pwm(i) => self.pwm[i].read32(off),
            Device::Iwdg => self.iwdg.read32(off),
            Device::Adc => self.adc.read32(off),
            Device::Rtc => self.rtc.read32(off, &self.rcc),
            Device::Crc => self.crc.read32(off),
            Device::System => self.system.read32(addr),
            Device::Nvic | Device::SysTick => {
                let mut bytes = [0; 4];
                if matches!(dev, Device::Nvic) {
                    self.nvic.read(addr, &mut bytes)?
                } else {
                    self.systick.read(addr, &mut bytes)?
                }
                Ok(u32::from_le_bytes(bytes))
            }
        }?;
        self.refresh_interrupts();
        Ok(v)
    }

    /// Write an aligned word. RCC reset assertions take effect before the next access.
    /// A keyed AIRCR SYSRESETREQ performs a software warm reset.
    pub fn write32(&mut self, addr: u32, v: u32) -> Result<(), RegisterError> {
        if !addr.is_multiple_of(4) {
            return Err(Access);
        }
        let (dev, off) = self.decode(addr)?;
        match dev {
            Device::Rcc => {
                self.rcc.write32(off, v)?;
                self.apply_rcc(off, v)
            }
            Device::Gpio => self.gpio.write32(addr, v)?,
            Device::Exti => self.gpio.exti.write32(off, v)?,
            Device::Dma => self.dma.write32(addr, v)?,
            Device::Serial => self.serial.write32(addr, v)?,
            Device::Fdcan => self.fdcan.write32(addr, v)?,
            Device::Spi(i) => self.spi[i].write32(off, v)?,
            Device::I2c => self.i2c.write32(off, v)?,
            Device::Ospi => self.octospi.write32(off, v)?,
            Device::Usb => self.usb.write32(off, v)?,
            Device::Tim2 => self.tim2.write32(off, v)?,
            Device::Pwm(i) => {
                self.pwm[i].write32(off, v)?;
                if i == 1 && off == 0x14 {
                    self.advance_tim3(0)
                }
            }
            Device::Iwdg => self.iwdg.write32(off, v)?,
            Device::Adc => self.adc.write32(off, v)?,
            Device::Rtc => self.rtc.write32(off, v, &self.rcc)?,
            Device::Crc => self.crc.write32(off, v)?,
            Device::System => {
                self.system.write32(addr, v)?;
                if addr == 0xe000_ed0c && v >> 16 == 0x05fa {
                    if v & 4 != 0 {
                        self.warm_reset(ResetCause::Software)
                    } else {
                        self.nvic.write(addr, &v.to_le_bytes())?
                    }
                }
            }
            Device::Nvic => self.nvic.write(addr, &v.to_le_bytes())?,
            Device::SysTick => self.systick.write(addr, &v.to_le_bytes())?,
        }
        self.refresh_interrupts();
        Ok(())
    }

    fn read_lane(&mut self, addr: u32, width: u32) -> Result<u32, RegisterError> {
        let (dev, off) = self.decode(addr)?;
        let result = match dev {
            Device::Rcc if width == 2 => self.rcc.read16(off)?.into(),
            Device::Iwdg if width == 2 => self.iwdg.read16(off)?.into(),
            Device::Tim2 if width == 2 => self.tim2.read16(off)?.into(),
            Device::Pwm(i) if width == 2 => self.pwm[i].read16(off)?.into(),
            Device::Adc if width == 2 && off == 0x40 => self.adc.read32(off)?,
            Device::Dma if addr >= MUX => self.dma.read32(addr & !3)? >> (8 * (addr & 3)),
            Device::Gpio => self.gpio.read32(addr & !3)? >> (8 * (addr & 3)),
            Device::Serial if off == 36 => self.serial.read32(addr)?,
            Device::Spi(i) if width == 1 => self.spi[i].read8(off)?.into(),
            Device::I2c if width == 1 => self.i2c.read8(off)?.into(),
            Device::Ospi if width == 1 => self.octospi.read8(off)?.into(),
            Device::Nvic => {
                let mut bytes = [0; 4];
                self.nvic.read(addr, &mut bytes[..width as usize])?;
                u32::from_le_bytes(bytes)
            }
            _ => return Err(Access),
        };
        self.refresh_interrupts();
        Ok(result)
    }

    fn write_lane(&mut self, addr: u32, width: u32, v: u32) -> Result<(), RegisterError> {
        let (dev, off) = self.decode(addr)?;
        match dev {
            Device::Rcc if width == 2 => {
                self.rcc.write16(off, v as u16)?;
                self.gpio.exti.set_csi_running(self.rcc.csi_running());
            }
            Device::Iwdg if width == 2 => self.iwdg.write16(off, v as u16)?,
            Device::Tim2 if width == 2 => self.tim2.write16(off, v as u16)?,
            Device::Pwm(i) if width == 2 => {
                self.pwm[i].write16(off, v as u16)?;
                if i == 1 && off == 0x14 {
                    self.advance_tim3(0)
                }
            }
            Device::Crc if width == 2 => self.crc.write16(off, v as u16)?,
            Device::Crc if width == 1 => self.crc.write8(off, v as u8)?,
            Device::Dma if addr >= MUX => self.dma.write32(
                addr & !3,
                merge(self.dma.read32(addr & !3)?, addr, width, v),
            )?,
            Device::Gpio if off & !3 != 16 => self.gpio.write32(
                addr & !3,
                merge(self.gpio.read32(addr & !3)?, addr, width, v),
            )?,
            Device::Serial if off == 40 => self.serial.write32(addr, v)?,
            Device::Spi(i) if width == 1 => self.spi[i].write8(off, v as u8)?,
            Device::I2c if width == 1 => self.i2c.write8(off, v as u8)?,
            Device::Ospi if width == 1 => self.octospi.write8(off, v as u8)?,
            Device::Nvic => self.nvic.write(addr, &v.to_le_bytes()[..width as usize])?,
            _ => return Err(Access),
        }
        self.refresh_interrupts();
        Ok(())
    }

    /// Read an aligned halfword where the selected register supports it.
    pub fn read16(&mut self, addr: u32) -> Result<u16, RegisterError> {
        if addr & 1 != 0 {
            return Err(Access);
        }
        Ok(self.read_lane(addr, 2)? as u16)
    }

    /// Write an aligned halfword. Unsupported widths fail without a wider transaction.
    pub fn write16(&mut self, addr: u32, v: u16) -> Result<(), RegisterError> {
        if addr & 1 != 0 {
            return Err(Access);
        }
        self.write_lane(addr, 2, v.into())
    }

    /// Read a data byte or an individual implemented register lane.
    pub fn read8(&mut self, addr: u32) -> Result<u8, RegisterError> {
        Ok(self.read_lane(addr, 1)? as u8)
    }

    /// Write a data byte or an individual implemented register lane.
    pub fn write8(&mut self, addr: u32, v: u8) -> Result<(), RegisterError> {
        self.write_lane(addr, 1, v.into())
    }

    /// Read an aligned doubleword from shared FDCAN message RAM.
    pub fn read64(&mut self, addr: u32) -> Result<u64, RegisterError> {
        if !self.active(CAN) {
            return Err(State);
        }
        let v = self.fdcan.read64(addr)?;
        self.refresh_interrupts();
        Ok(v)
    }

    /// Write an aligned doubleword to shared FDCAN message RAM.
    pub fn write64(&mut self, addr: u32, v: u64) -> Result<(), RegisterError> {
        if !self.active(CAN) {
            return Err(State);
        }
        self.fdcan.write64(addr, v)?;
        self.refresh_interrupts();
        Ok(())
    }

    /// Inspect a PWM timer channel's active output state before GPIO routing.
    /// `base` is one of TIM1, TIM3, TIM5 or TIM12, and `channel` is 1-based.
    pub fn pwm_output(&self, base: u32, channel: u8) -> Result<PwmOutput, RegisterError> {
        let i = PWM.iter().position(|&(b, _)| b == base).ok_or(Access)?;
        if !self.active(base) {
            return Err(State);
        }
        self.pwm[i].channel_output(channel)
    }

    /// Change a board input, then deliver any routed EXTI interrupt.
    pub fn set_external(
        &mut self,
        port: u8,
        pin: u8,
        drive: Option<bool>,
    ) -> Result<(), RegisterError> {
        self.gpio.set_external(port, pin, drive)?;
        self.refresh_interrupts();
        Ok(())
    }

    /// Supply an observation at a clocked UART receiver, after AF routing.
    pub fn serial_input(&mut self, base: u32, event: RxEvent) -> Result<(), RegisterError> {
        if !self.active(base) {
            return Err(State);
        }
        self.serial.input(base, event)?;
        self.refresh_interrupts();
        Ok(())
    }

    /// Deliver sampled CAN bits to a clocked controller, using bus numbers 1–3.
    pub fn can_bits(&mut self, bus: u8, level: CanLevel, bits: u32) -> Result<(), RegisterError> {
        if !self.active(CAN) {
            return Err(State);
        }
        self.fdcan.observe_bits(bus, level, bits)?;
        self.refresh_interrupts();
        Ok(())
    }

    /// Run one frame arbitration on a clocked controller and refresh its interrupt lines.
    pub fn arbitrate(
        &mut self,
        bus: u8,
        peer: Option<&CanFrame>,
    ) -> Result<Option<CanFrame>, RegisterError> {
        if !self.active(CAN) {
            return Err(State);
        }
        let result = self.fdcan.arbitrate(bus, peer)?;
        self.refresh_interrupts();
        Ok(result)
    }

    /// Run one standard or extended frame arbitration on a clocked controller.
    pub fn arbitrate_wire(
        &mut self,
        bus: u8,
        peer: Option<WireFrame>,
    ) -> Result<Option<WireFrame>, RegisterError> {
        if !self.active(CAN) {
            return Err(State);
        }
        let result = self.fdcan.arbitrate_wire(bus, peer)?;
        self.refresh_interrupts();
        Ok(result)
    }

    /// Select the next eligible exception, including current external stimulus.
    pub fn select(&mut self, primask: bool) -> Option<Exception> {
        self.refresh_interrupts();
        self.nvic.select(primask)
    }

    /// Select the next eligible exception honoring PRIMASK, FAULTMASK and BASEPRI.
    pub fn select_masked(
        &mut self,
        primask: bool,
        faultmask: bool,
        basepri: u8,
    ) -> Option<Exception> {
        self.refresh_interrupts();
        self.nvic.select_masked(primask, faultmask, basepri)
    }

    /// Sample all modeled level-sensitive sources and synchronize serial pad drivers.
    pub fn refresh_interrupts(&mut self) {
        for (j, id) in [24, 27].into_iter().enumerate() {
            if self.dma.stream_for(id).is_none() {
                self.timer_requests[j] = 0;
            }
        }
        let mut levels = [false; 163];
        for (i, p) in PORTS.iter().enumerate() {
            let active = self.active(p.base);
            self.serial.drive(i, &mut self.gpio, active);
            levels[p.irq as usize] = active && self.serial.irq(i);
        }
        for irq in self.gpio.exti.pending_irqs() {
            levels[irq as usize] = true
        }
        for irq in self.dma.pending_irqs() {
            levels[irq as usize] = true
        }
        if self.active(CAN) {
            for irq in self.fdcan.pending_irqs() {
                levels[irq as usize] = true
            }
        }
        for (i, irq) in [35, 36, 51].into_iter().enumerate() {
            levels[irq] = self.active(SPI[i]) && self.spi[i].interrupt_pending()
        }
        levels[31] = self.active(I2C) && self.i2c.event_interrupt_pending();
        levels[32] = self.active(I2C) && self.i2c.error_interrupt_pending();
        levels[92] = self.active(OSPI) && self.octospi.interrupt_pending();
        levels[77] = self.active(USB) && self.usb.irq_asserted();
        levels[28] = self.active(TIM2) && self.tim2.interrupt_pending();
        levels[18] = self.active(ADC) && self.adc.interrupt_pending();
        levels[80] = self.active(0x4802_1800) && self.system.rng.interrupt_pending();
        if self.active(PWM[0].0) {
            let pending =
                self.pwm[0].read32(12).expect("DIER") & self.pwm[0].read32(16).expect("SR");
            levels[25] = pending & 1 != 0;
            levels[27] = pending & 30 != 0;
        }
        for (i, irq) in [(1, 29), (2, 50), (3, 43)] {
            levels[irq] = self.active(PWM[i].0) && self.pwm[i].interrupt_pending()
        }
        for irq in [6, 7, 8, 9, 10, 18, 23, 25, 27, 28, 29] {
            self.nvic
                .set_level(irq, levels[irq as usize])
                .expect("wired STM32H723 IRQ");
        }
        for irq in [31, 32, 35, 36, 40, 43, 50, 51, 77, 80, 92] {
            self.nvic
                .set_level(irq, levels[irq as usize])
                .expect("wired STM32H723 IRQ");
        }
        for irq in dma_dual::IRQS {
            self.nvic
                .set_level(irq, levels[irq as usize])
                .expect("wired STM32H723 IRQ");
        }
        for pair in fdcan_bank::IRQS {
            for irq in pair {
                self.nvic
                    .set_level(irq, levels[irq as usize])
                    .expect("wired STM32H723 IRQ");
            }
        }
        for p in PORTS {
            self.nvic
                .set_level(p.irq, levels[p.irq as usize])
                .expect("wired STM32H723 IRQ");
        }
    }

    /// Grant one pending DMA beat. Highest PL wins, then lowest global stream number.
    /// A failed memory callback consumes the grant and raises TEIF. A peripheral or
    /// width mismatch returns an error without consuming a request.
    pub fn pump_dma(&mut self, memory: &mut impl DmaMemory) -> Result<bool, RegisterError> {
        let mut best = None;
        let mut offer = |id: u8| {
            if let Some(i) = self.dma.stream_for(id) {
                let candidate = (self.dma.priority(i), core::cmp::Reverse(i), id);
                if best.is_none_or(|old| candidate > old) {
                    best = Some(candidate)
                }
            }
        };
        for port in PORTS {
            if self.active(port.base) {
                for id in self.serial.dma_requests(port.base)?.into_iter().flatten() {
                    offer(id)
                }
            }
        }
        if self.active(PWM[1].0) {
            for (i, id) in [24, 27].into_iter().enumerate() {
                if self.timer_requests[i] > 0 {
                    offer(id)
                }
            }
        }
        let Some((_, _, id)) = best else {
            if self.dma.pump_flush(memory) || self.dma.pump_m2m(memory) {
                self.refresh_interrupts();
                return Ok(true);
            }
            return Ok(false);
        };
        if matches!(id, 24 | 27) {
            if let Some(value) = self.dma.transmit(id, 0x4000_0438, 2, memory)? {
                self.pwm[1].write16(0x38, value)?;
            }
            self.timer_requests[usize::from(id == 27)] -= 1;
        } else {
            let i = PORTS
                .iter()
                .position(|p| id == p.rx || id == p.rx + 1)
                .ok_or(Access)?;
            let p = &PORTS[i];
            if id == p.rx {
                let byte = self.serial.front(i).ok_or(State)?;
                self.dma.receive(id, p.base + 36, 1, byte.into(), memory)?;
                self.serial.read32(p.base + 36)?;
            } else if let Some(byte) = self.dma.transmit(id, p.base + 40, 1, memory)? {
                self.serial.write32(p.base + 40, byte.into())?;
            }
        }
        self.refresh_interrupts();
        Ok(true)
    }

    /// Advance the independent watchdog. Return true if it reset the SoC.
    pub fn advance_lsi_cycles(&mut self, cycles: u64) -> bool {
        if self.halted && self.system.dbgmcu.freezes_iwdg() {
            return false;
        }
        if !self.iwdg.advance_lsi_cycles(cycles) {
            return false;
        }
        self.warm_reset(ResetCause::IndependentWatchdog);
        true
    }

    fn reg(&self, off: u32) -> u32 {
        self.rcc.read32(off).expect("implemented clock register")
    }

    fn oscillator(&self, source: u32) -> u64 {
        let cr = self.reg(0);
        match source {
            0 if cr & 1 != 0 => 64_000_000 >> (cr >> 3 & 3),
            1 if cr & 128 != 0 => 4_000_000,
            2 if cr & (1 << 16) != 0 => self.hse_hz.into(),
            _ => 0,
        }
    }
    // Integer PLL outputs P, Q and R. RM0468 §§8.7.9–21.
    fn pll(&self, index: u32, output: u32) -> u64 {
        let sel = self.reg(0x28);
        let m = sel >> (4 + 8 * index) & 63;
        if m == 0
            || self.reg(0) & (1 << (24 + 2 * index)) == 0
            || self.reg(0x2c) & (1 << (16 + 3 * index + output)) == 0
        {
            return 0;
        }
        let div = self.reg(0x30 + 8 * index);
        let post = (div >> [9, 16, 24][output as usize] & 127) + 1;
        self.oscillator(sel & 3) * u64::from((div & 511) + 1) / u64::from(m * post)
    }

    fn serial_hz(&self, apb2: bool) -> u64 {
        let shift = if apb2 { 3 } else { 0 };
        match self.reg(0x54) >> shift & 7 {
            0 if apb2 => self.rcc.pclk2_hz(),
            0 => self.rcc.pclk1_hz(),
            1 => self.pll(1, 1),
            2 => self.pll(2, 1),
            3 => self.oscillator(0),
            4 => self.oscillator(1),
            _ => 0,
        }
    }

    fn advance_tim3(&mut self, clocks: u32) {
        let events = self.pwm[1].advance_clocks(clocks);
        for (j, count) in [events.channel_dma[1], events.update_dma]
            .into_iter()
            .enumerate()
        {
            if self.dma.stream_for([24, 27][j]).is_some() {
                self.timer_requests[j] = self.timer_requests[j].saturating_add(count);
            }
        }
    }

    /// Advance the running clocks. Supply watchdog cycles, sampled CAN levels,
    /// ADC completion, external traffic and DMA service separately.
    pub fn advance_us(&mut self, elapsed_us: u32) {
        if !self.halted {
            let div = [1, 1, 1, 1, 1, 1, 1, 1, 2, 4, 8, 16, 64, 128, 256, 512]
                [(self.reg(0x18) >> 8 & 15) as usize];
            let hz = self.rcc.sysclk_hz() / div;
            let cycles = ticks(&mut self.phases[0], elapsed_us, hz);
            let reference = cycles + self.phases[1];
            self.phases[1] = reference % 8;
            if self.systick.advance(cycles, reference / 8) {
                self.nvic.pend(Exception::SysTick).expect("SysTick");
            }
        }
        if self.active(TIM2) {
            let hz = self.rcc.tim_ker_hz(PwmTimerKind::Tim3);
            batches(ticks(&mut self.phases[2], elapsed_us, hz), |n| {
                self.tim2.advance_clocks(n)
            });
        }
        for (i, (base, kind)) in PWM.into_iter().enumerate() {
            if !self.active(base) {
                continue;
            }
            let clocks = ticks(
                &mut self.phases[i + 3],
                elapsed_us,
                self.rcc.tim_ker_hz(kind),
            );
            batches(clocks, |n| {
                if i == 1 {
                    self.advance_tim3(n)
                } else {
                    self.pwm[i].advance_clocks(n);
                }
            });
        }
        for (i, p) in PORTS.iter().enumerate() {
            if self.active(p.base) {
                self.serial
                    .advance_us(i, elapsed_us, self.serial_hz(p.enr == 0xf0))
            }
        }
        let per = self.oscillator(self.reg(0x4c) >> 28 & 3);
        let spi_hz = match self.reg(0x50) >> 12 & 7 {
            0 => self.pll(0, 1),
            1 => self.pll(1, 0),
            2 => self.pll(2, 0),
            4 => per,
            _ => 0,
        };
        for (i, base) in SPI.into_iter().enumerate() {
            if self.active(base) {
                batches(ticks(&mut self.phases[i + 7], elapsed_us, spi_hz), |n| {
                    self.spi[i].advance_kernel_clocks(n)
                });
            }
        }
        if self.active(OSPI) {
            let hz = match self.reg(0x4c) >> 4 & 3 {
                0 => self.rcc.hclk_hz(),
                1 => self.pll(0, 1),
                2 => self.pll(1, 2),
                _ => per,
            };
            batches(ticks(&mut self.phases[10], elapsed_us, hz), |n| {
                self.octospi.advance_kernel_clocks(n)
            });
        }
        if self.active(USB) && self.rcc.usb_ker_hz() != 0 {
            self.usb.advance_us(elapsed_us)
        }
        if self.active(CAN) {
            for bus in 1..=3 {
                let _ = self.fdcan.pump_loopback(bus);
            }
        }
        self.refresh_interrupts();
    }
}

fn merge(old: u32, addr: u32, width: u32, value: u32) -> u32 {
    let shift = 8 * (addr & 3);
    let mask = ((1 << (width * 8)) - 1) << shift;
    old & !mask | value << shift
}

fn ticks(phase: &mut u64, us: u32, hz: u64) -> u64 {
    let total = u128::from(us) * u128::from(hz) + u128::from(*phase);
    *phase = (total % 1_000_000) as u64;
    (total / 1_000_000) as u64
}

fn batches(mut clocks: u64, mut advance: impl FnMut(u32)) {
    while clocks > u64::from(u32::MAX) {
        advance(u32::MAX);
        clocks -= u64::from(u32::MAX)
    }
    advance(clocks as u32)
}
