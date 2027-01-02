use super::*;
use RegisterError::{Access, State};
use std::collections::BTreeMap;

type Read = Result<u32, RegisterError>;

fn word<E>(f: impl FnOnce(&mut [u8]) -> Result<(), E>) -> Result<u32, E> {
    let mut bytes = [0; 4];
    f(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn standalone(name: &str, off: u32) -> Read {
    let addr = base(name) + off;
    match name {
        "RCC" | "PWR" => Rcc::new(0).read32(addr - base("RCC")),
        "EXTI" | "SYSCFG" => Exti::default().read32(addr - base("EXTI")),
        "DMA1" | "DMA2" | "DMAMUX1" => DmaController::default().read32(addr),
        "FDCAN1" | "FDCAN2" | "FDCAN3" | "FDCANCCU" => FdcanBank::default().read32(addr),
        "SPI1" | "SPI2" | "SPI3" => Spi::new(|_| 255).read32(off),
        "I2C1" => I2c::new(NoTarget).read32(off),
        "OCTOSPI1" => OctoSpi::default().read32(off),
        "USB_OTG_HS" => UsbOtgHs::default().read32(off),
        "TIM2" => Tim2::default().read32(off),
        "TIM1" => PwmTimer::new(PwmTimerKind::Tim1).read32(off),
        "TIM3" => PwmTimer::new(PwmTimerKind::Tim3).read32(off),
        "TIM5" => PwmTimer::new(PwmTimerKind::Tim5).read32(off),
        "TIM12" => PwmTimer::new(PwmTimerKind::Tim12).read32(off),
        "ADC1" => Adc1::default().read32(off),
        "IWDG1" => Iwdg::default().read32(off),
        "RTC" => RtcBackup::default().read32(off, &Rcc::new(0)),
        "OCTOSPIM" | "RNG" | "CRS" | "DBGMCU" | "FLASH" => SystemBlock::default().read32(addr),
        "BDMA" | "DMAMUX2" => Bdma::default().read32(addr),
        "CRC" => CrcUnit::default().read32(off),
        "WWDG1" => Wwdg1::default().read32(off),
        "ADC3" => Adc3::default().read32(off),
        "DCMI" => Dcmi::default().read32(off),
        n if n.starts_with("GPIO") => GpioBanks::default().read32(addr),
        n if SERIAL.contains(&n) => SerialBank::default().read32(addr),
        _ => panic!("{name}"),
    }
}

fn hex(s: &str) -> u32 {
    u32::from_str_radix(s, 16).unwrap()
}

type Registers<'a> = BTreeMap<u32, (&'a str, Read)>;

fn expected<'a>(name: &str, section: &'a str) -> Registers<'a> {
    let mut regs = Registers::new();
    for row in section.lines().filter(|row| !row.starts_with('@')) {
        let mut cols = row.split_whitespace();
        let off = hex(cols.next().unwrap());
        let reg = cols.next().unwrap();
        let reset = hex(cols.next_back().unwrap());
        let value = match (name, off) {
            // HSI startup has completed. RM0468 §8.7.2 gives 1 before HSIRDY.
            ("RCC", 0) => Ok(reset | 4),
            // §11.4.5 leaves IDR unspecified. Sample undriven debug pins with reset pulls.
            ("GPIOA", 16) => Ok(0xa000),
            ("GPIOB", 16) => Ok(16),
            ("DCMI", 40) | ("RNG", 8 | 16) | ("I2C1", 36) => Err(State),
            _ => Ok(reset),
        };
        assert!(regs.insert(off, (reg, value)).is_none());
    }
    if name == "USB_OTG_HS" {
        // RM0468 §§62.14.18–19, 54–62. SVD omits GHWCFG4 and EP8 and misplaces EP6/7.
        regs.insert(0x50, ("OTG_HS_GHWCFG4", Ok(0xe3f0_0030)));
        for i in 0..=8 {
            let stride = 32 * i;
            if i > 0 {
                regs.insert(0x100 + 4 * i, ("DIEPTXF", Ok(0x0200_0200 + 512 * i)));
            }
            regs.insert(0x900 + stride, ("DIEPCTL", Ok(0)));
            regs.insert(0x908 + stride, ("DIEPINT", Ok(128)));
            regs.insert(0x910 + stride, ("DIEPTSIZ", Ok(0)));
            regs.insert(0x918 + stride, ("DTXFSTS", Ok(512)));
            regs.insert(
                0xb00 + stride,
                ("DOEPCTL", Ok(if i == 0 { 0x8000 } else { 0 })),
            );
            regs.insert(0xb08 + stride, ("DOEPINT", Ok(128)));
            regs.insert(0xb10 + stride, ("DOEPTSIZ", Ok(0)));
        }
        regs.insert(0x1000, ("FIFO0", Err(State)));
    }
    regs
}

fn check_other_models(name: &str, off: u32, value: Read) {
    let addr = base(name) + off;
    let check = |result: Read| assert_eq!(result, value, "{name} at {addr:#x}");
    match name {
        "DMA1" | "DMAMUX1" | "FDCAN1" | "USART3" | "UART5"
            if (name != "DMAMUX1" || off < 32)
                && (name != "DMA1" || off < 0x10 || (off - 0x10) % 24 != 16)
                && (name != "FDCAN1" || !matches!(off, 0x90 | 0x94 | 0x98 | 0x9c | 0xd4 | 0xdc | 0xe4)) =>
        {
            check(word(|b| Interrupts::default().read(addr, b)));
            if name == "DMA1" || name == "DMAMUX1" {
                check(word(|b| Dma1::default().read(addr, b)));
            }
            if name == "FDCAN1" {
                check(Fdcan1::default().read32(addr));
            }
        }
        "GPIOD" if off != 16 => {
            let mut port = Gpiod::default();
            let (en, mask) = clocks::gate(name, false).unwrap();
            port.write(en, &mask.to_le_bytes()).unwrap();
            port.advance_ahb_clocks(2);
            check(word(|b| port.read(addr, b)));
            if matches!(off, 20 | 24) {
                check(word(|b| GpioOutput::default().read(off, b)).map_err(|_| Access));
            }
        }
        "RCC" if matches!(off, 0x88 | 0xe0 | 0x140) => {
            check(word(|b| Gpiod::default().read(addr, b)))
        }
        "RTC" if off >= 0x50 => check(RtcCalendar::default().read_backup(off, &Rcc::new(0))),
        _ => (),
    }
    if name == "FDCAN1" && matches!(off, 0x18 | 0x1c | 0x44 | 0x50) {
        check(FdcanRecovery::default().read32(off));
    }
    if name == "USART1" && matches!(off, 0 | 8) {
        check(UsartTx::default().read32(off));
    }
}

#[test]
fn every_modeled_register_matches_the_reference_at_reset() {
    let mut blocks = 0;
    let mut count = 0;
    for section in include_str!("../registers.txt").trim().split("\n\n") {
        for header in section.lines().map_while(|s| s.strip_prefix('@')) {
            let (name, addr) = header.split_once(' ').unwrap();
            let start = hex(addr);
            assert_eq!(base(name), start, "{name} metapac vs SVD");
            let mut bus = Stm32h723::default();
            let mapped = !matches!(name, "WWDG1" | "ADC3" | "DCMI" | "BDMA" | "DMAMUX2");
            if mapped {
                let check = match name {
                    "RTC" => 0x50,
                    "SYSCFG" => 8,
                    _ => 0,
                };
                clocks::check_gate(&mut bus, name, start + check);
                clocks::enable(&mut bus, name);
            }
            let regs = expected(name, section);
            blocks += 1;
            count += regs.len();
            let end = match name {
                "USB_OTG_HS" => 0x40000,
                "DBGMCU" => 0x1000,
                _ => 0x400,
            };
            for off in (0..end).step_by(4) {
                let (reg, value) = regs
                    .get(&off)
                    .copied()
                    .unwrap_or(("unmodeled", Err(Access)));
                let addr = start + off;
                if (name.starts_with("SPI") && off == 0x30) || (name == "OCTOSPI1" && off == 0x50) {
                    let byte = if name == "OCTOSPI1" {
                        OctoSpi::default().read8(off)
                    } else {
                        Spi::new(|_| 255).read8(off)
                    };
                    assert_eq!(byte, Err(State), "{name}.{reg}");
                    assert_eq!(bus.read8(addr), Err(State), "{name}.{reg}");
                    continue;
                }
                if name == "RTC" && off < 0x50 {
                    assert_eq!(RtcCalendar::default().read32(off), value, "RTC.{reg}");
                    assert_eq!(bus.read32(addr), Err(Access), "RTC backup only");
                    continue;
                }
                assert_eq!(
                    standalone(name, off),
                    value,
                    "standalone {name}.{reg} at {addr:#x}"
                );
                if mapped {
                    assert_eq!(bus.read32(addr), value, "bus {name}.{reg} at {addr:#x}");
                }
                if regs.contains_key(&off) {
                    check_other_models(name, off, value);
                }
            }
        }
    }
    assert_eq!((blocks, count), (52, 774));
    println!("{blocks} peripheral bases, {count} register and data offsets");
}

// Cortex-M7 registers are outside the device SVD. PM0253 Rev 6 Tables 14, 40, 50,
// 71, 81, 84 and 100. RM0468 Rev 3 §19.1.1 supplies the device-specific calibration.
#[test]
fn core_readbacks_match_the_h723_configuration() {
    let mut soc = Stm32h723::default();
    let mut replay = Interrupts::default();
    for (off, expected) in [
        (0x10, Ok(4)),
        (0x14, Err(State)),
        (0x18, Err(State)),
        (0x1c, Ok(1000)),
    ] {
        let addr = 0xe000_e000 + off;
        assert_eq!(word(|b| SysTick::default().read(addr, b)), expected);
        assert_eq!(word(|b| replay.read(addr, b)), expected);
        assert_eq!(soc.read32(addr), expected);
    }
    // RETTOBASE reads high until nested. AIRCR reads back VECTKEYSTAT.
    let mut nvic = vec![
        (0xd04, 0x800),
        (0xd0c, 0xfa05_0000),
        (0xd18, 0),
        (0xd1c, 0),
        (0xd20, 0),
    ];
    for first in [0x100, 0x180, 0x200, 0x280, 0x300] {
        nvic.extend((0..6).map(|i| (first + 4 * i, 0)));
    }
    nvic.extend((0..41).map(|i| (0x400 + 4 * i, 0)));
    for (off, reset) in nvic {
        let addr = 0xe000_e000 + off;
        assert_eq!(word(|b| Nvic::default().read(addr, b)), Ok(reset));
        if !matches!(off, 0xd18 | 0xd1c) {
            assert_eq!(word(|b| replay.read(addr, b)), Ok(reset));
        }
        assert_eq!(soc.read32(addr), Ok(reset));
    }
    assert_eq!(word(|b| replay.read(0xe000_ed08, b)), Ok(0));
    // BP always reads high. Table 14 selects 16 MPU regions and a 32 KiB D-cache.
    for (off, reset) in [
        (0xd0c, 0xfa05_0000),
        (0xd14, 0x40200),
        (0xd24, 0),
        (0xd28, 0),
        (0xd2c, 0),
        (0xd34, 0),
        (0xd38, 0),
        (0xd80, 0xf01f_e019),
        (0xd84, 0),
        (0xd88, 0),
        (0xd90, 0x1000),
        (0xd94, 0),
        (0xd98, 0),
        (0xd9c, 0),
        (0xda0, 0),
        (0xf50, 0),
        (0xf5c, 0),
        (0xf60, 0),
        (0xf68, 0),
        (0xf6c, 0),
        (0xf70, 0),
        (0xf74, 0),
    ] {
        let addr = 0xe000_e000 + off;
        assert_eq!(SystemBlock::default().read32(addr), Ok(reset), "{addr:#x}");
        assert_eq!(soc.read32(addr), Ok(reset), "{addr:#x}");
    }
}

#[test]
fn fdcan_message_memory_spans_the_documented_shared_window() {
    let mut bus = Stm32h723::default();
    clocks::enable(&mut bus, "FDCAN1");
    let mut bank = FdcanBank::default();
    let mut one = Fdcan1::default();
    let mut replay = Interrupts::default();
    for off in (0..0x2800).step_by(4) {
        let addr = base("FDCANRAM") + off;
        assert_eq!(bank.read32(addr), Ok(0));
        assert_eq!(bus.read32(addr), Ok(0));
        assert_eq!(one.read32(addr), Ok(0));
        assert_eq!(word(|b| replay.read(addr, b)), Ok(0));
    }
}
