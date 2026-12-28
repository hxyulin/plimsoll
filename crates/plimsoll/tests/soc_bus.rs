//! RM0468 Rev 3 Tables 7, 53, 118, 140 and §§8, 11, 15, 20, 44, 50, 51, 53, 61.
//! DS13313 Rev 5 Table 8. PM0253 Rev 6 §§4.2–4.

use plimsoll::stm32h723::soc::{DmaMemory, NoTarget, PinLevel, Stm32h723};
use plimsoll::stm32h723::{CanFrame, CanLevel, Exception, RegisterError, ResetCause, RxEvent};

#[test]
fn gpio_edges_reach_only_the_selected_exti_line_and_reset_releases_the_driver() {
    let mut soc = Stm32h723::default();
    assert_eq!(soc.write32(0x5802_1c00, 0), Err(RegisterError::State));
    soc.write32(0x5802_44e0, 128).unwrap();
    soc.write32(0x5802_44f4, 2).unwrap();
    soc.write32(0x5800_0408, 7).unwrap();
    soc.write32(0x5800_0000, 1).unwrap();
    soc.write32(0x5800_0004, 1).unwrap();
    soc.write32(0x5800_0080, 1).unwrap();
    soc.write32(0xe000_e100, 64).unwrap();
    soc.set_external(7, 0, Some(true)).unwrap();
    assert_eq!(soc.select(false), None);
    soc.write32(0x5802_1c00, 0).unwrap();
    assert_eq!(soc.read32(0x5802_1c10), Ok(1));
    assert_eq!(soc.select(false), Some(Exception::External(6)));
    soc.nvic.accept(Exception::External(6), false).unwrap();
    soc.write32(0x5800_0088, 1).unwrap();
    soc.nvic.complete(Exception::External(6)).unwrap();
    assert_eq!(soc.select(false), None);
    soc.set_external(7, 0, Some(false)).unwrap();
    assert_eq!(soc.read32(0x5800_0088), Ok(1));
    soc.write32(0x5802_1c00, 1).unwrap();
    soc.write16(0x5802_1c18, 1).unwrap();
    assert_eq!(soc.gpio.level(7, 0), Ok(PinLevel::Contention));
    soc.write32(0x5802_4488, 128).unwrap();
    assert_eq!(soc.read32(0x5802_1c00), Err(RegisterError::State));
    soc.write32(0x5802_4488, 0).unwrap();
    assert_eq!(soc.read32(0x5802_1c00), Ok(u32::MAX));
    assert_eq!(soc.gpio.level(7, 0), Ok(PinLevel::Low));
}

#[test]
fn each_uart_requires_its_own_apb_clock_and_reset_clears_only_that_port() {
    for (base, enable, reset, bit) in [
        (0x4001_1000, 0x5802_44f0, 0x5802_4498, 4),
        (0x4000_4400, 0x5802_44e8, 0x5802_4490, 17),
        (0x4000_4800, 0x5802_44e8, 0x5802_4490, 18),
        (0x4000_5000, 0x5802_44e8, 0x5802_4490, 20),
        (0x4000_7800, 0x5802_44e8, 0x5802_4490, 30),
        (0x4000_7c00, 0x5802_44e8, 0x5802_4490, 31),
        (0x4001_1800, 0x5802_44f0, 0x5802_4498, 6),
        (0x4001_1c00, 0x5802_44f0, 0x5802_4498, 7),
    ] {
        let mut soc = Stm32h723::default();
        assert_eq!(soc.read32(base), Err(RegisterError::State));
        soc.write32(enable, 1 << bit).unwrap();
        soc.write32(base + 12, 64).unwrap();
        soc.write32(enable, 0).unwrap();
        assert_eq!(soc.write32(base + 12, 16), Err(RegisterError::State));
        soc.write32(enable, 1 << bit).unwrap();
        assert_eq!(soc.read32(base + 12), Ok(64));
        soc.write32(reset, 1 << bit).unwrap();
        assert_eq!(soc.read32(base), Err(RegisterError::State));
        soc.write32(reset, 0).unwrap();
        assert_eq!(soc.read32(base + 12), Ok(0));
    }
}

#[test]
fn rs485_drives_pd4_and_pb14_until_the_release_guard_expires() {
    let mut soc = Stm32h723::default();
    soc.write32(0x5802_44e0, 10).unwrap();
    soc.write32(0x5802_44e8, 0x60000).unwrap();
    for (base, gpio, pin) in [
        (0x4000_4400, 0x5802_0c00, 4),
        (0x4000_4800, 0x5802_0400, 14),
    ] {
        soc.write32(gpio, 2 << (2 * pin)).unwrap();
        soc.write32(gpio + 32 + 4 * (pin / 8), 7 << (4 * (pin % 8)))
            .unwrap();
        soc.write32(base + 12, 64).unwrap();
        soc.write32(base + 8, 1 << 14).unwrap();
        soc.write32(base, (8 << 21) | (8 << 16) | 9).unwrap();
        assert_eq!(soc.read32(gpio + 16).unwrap() & (1 << pin), 0);
        soc.write8(base + 40, 42).unwrap();
        soc.advance_us(10);
        assert_eq!(soc.read32(gpio + 16).unwrap() & (1 << pin), 1 << pin);
        assert_eq!(soc.serial.take_tx(base), Ok(None));
        soc.advance_us(1);
        assert_eq!(soc.serial.take_tx(base), Ok(Some(42)));
        assert_eq!(soc.read32(gpio + 16).unwrap() & (1 << pin), 0);
    }
}
struct Memory([u8; 4]);
impl DmaMemory for Memory {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        let i = (addr - 0x2400_0000) as usize;
        dst.copy_from_slice(&self.0[i..i + dst.len()]);
        true
    }
    fn write(&mut self, addr: u32, src: &[u8]) -> bool {
        self.0[(addr - 0x3000_0000) as usize] = src[0];
        true
    }
}
#[test]
fn dma_reloads_a_receive_ring_and_finishes_transmission_before_the_stop_bit() {
    let mut soc = Stm32h723::default();
    let mut mem = Memory([0, 0, 35, 36]);
    assert_eq!(soc.read32(0x4002_0000), Err(RegisterError::State));
    soc.write32(0x5802_44d8, 1).unwrap();
    assert_eq!(soc.write8(0x4002_083c, 46), Err(RegisterError::State));
    soc.write32(0x5802_44d8, 3).unwrap();
    soc.write32(0x5802_44e8, 1 << 18).unwrap();
    soc.write32(0x4000_480c, 64).unwrap();
    soc.write32(0x4000_4808, 0xc0).unwrap();
    soc.write32(0x4000_4800, 0x2000_000d).unwrap();
    soc.write8(0x4002_0800, 45).unwrap();
    soc.write16(0x4002_083c, 46).unwrap();
    for (cr, par, addr, control) in [
        (0x4002_0010, 0x4000_4824, 0x3000_0000, 0x10_0511),
        (0x4002_04b8, 0x4000_4828, 0x2400_0002, 0x10_0451),
    ] {
        soc.write32(cr + 4, 2).unwrap();
        soc.write32(cr + 8, par).unwrap();
        soc.write32(cr + 12, addr).unwrap();
        soc.write32(cr, control).unwrap();
    }
    for byte in [11, 12, 13] {
        soc.serial_input(0x4000_4800, RxEvent::Byte(byte)).unwrap();
        assert_eq!(soc.pump_dma(&mut mem), Ok(true));
    }
    assert_eq!(mem.0, [13, 12, 35, 36]);
    assert_eq!(soc.read32(0x4002_0014), Ok(1));
    assert_eq!(soc.pump_dma(&mut mem), Ok(true));
    assert_eq!(soc.pump_dma(&mut mem), Ok(true));
    assert_eq!(soc.pump_dma(&mut mem), Ok(false));
    assert_eq!(soc.read32(0x4002_04bc), Ok(0));
    assert_eq!(soc.read32(0x4000_481c).unwrap() & 64, 0);
    soc.advance_us(20);
    assert_ne!(soc.read32(0x4000_481c).unwrap() & 64, 0);
    assert_eq!(soc.serial.take_tx(0x4000_4800), Ok(Some(35)));
    assert_eq!(soc.serial.take_tx(0x4000_4800), Ok(Some(36)));
    assert_eq!(soc.read32(0xe000_e200).unwrap() & (1 << 11), 1 << 11);
    assert_eq!(soc.read32(0xe000_e208).unwrap() & 64, 64);
}

#[test]
fn tim3_updates_request_one_halfword_per_period() {
    let mut soc = Stm32h723::default();
    let mut mem = Memory([23, 0, 42, 0]);
    soc.write32(0x5802_44d8, 2).unwrap();
    soc.write32(0x5802_44e8, 2).unwrap();
    soc.write32(0x4002_0820, 27).unwrap();
    soc.write32(0x4002_0414, 2).unwrap();
    soc.write32(0x4002_0418, 0x4000_0438).unwrap();
    soc.write32(0x4002_041c, 0x2400_0000).unwrap();
    soc.write32(0x4002_0410, 0x2c41).unwrap();
    soc.write16(0x4000_042c, 63).unwrap();
    soc.write16(0x4000_040c, 256).unwrap();
    soc.write16(0x4000_0400, 1).unwrap();
    for expected in [23, 42] {
        assert_eq!(soc.pump_dma(&mut mem), Ok(false));
        soc.advance_us(1);
        assert_eq!(soc.pump_dma(&mut mem), Ok(true));
        assert_eq!(soc.read16(0x4000_0438), Ok(expected));
    }
}

#[test]
fn the_nvic_dispatches_can_uart_timer_and_systick_in_priority_order() {
    let mut soc = Stm32h723::default();
    soc.write32(0x5802_44ec, 256).unwrap();
    soc.write32(0x5802_44e8, 0x40001).unwrap();
    soc.write32(0xe000_e100, 1 << 28).unwrap();
    soc.write32(0xe000_e104, 1 << 7).unwrap();
    soc.write32(0xe000_e114, 1).unwrap();
    soc.write8(0xe000_e41c, 0x60).unwrap();
    soc.write8(0xe000_e427, 0x40).unwrap();
    soc.write8(0xe000_e4a0, 0x20).unwrap();
    soc.write8(0xe000_ed23, 0x80).unwrap();
    soc.write32(0xe000_e014, 63).unwrap();
    soc.write32(0xe000_e018, 0).unwrap();
    soc.write32(0xe000_e010, 7).unwrap();
    soc.write32(0x4000_002c, 63).unwrap();
    soc.write32(0x4000_000c, 1).unwrap();
    soc.write32(0x4000_0000, 1).unwrap();
    soc.advance_us(1);
    soc.write32(0x4000_480c, 64).unwrap();
    soc.write32(0x4000_4800, 37).unwrap();
    soc.serial_input(0x4000_4800, RxEvent::Byte(7)).unwrap();
    soc.write32(0x4000_d418, 3).unwrap();
    soc.write32(0x4000_d4a0, 1 << 16).unwrap();
    soc.write32(0x4000_d454, 1).unwrap();
    soc.write32(0x4000_d458, 1).unwrap();
    soc.write32(0x4000_d45c, 2).unwrap();
    soc.write32(0x4000_d418, 0).unwrap();
    soc.can_bits(3, CanLevel::Recessive, 11).unwrap();
    let frame = CanFrame {
        id: 90,
        data: vec![],
        fd: false,
        brs: false,
    };
    soc.arbitrate(3, Some(&frame)).unwrap();
    assert_eq!(soc.select(true), None);
    for irq in [160, 39, 28] {
        let source = Exception::External(irq);
        assert_eq!(soc.select(false), Some(source));
        soc.nvic.accept(source, false).unwrap();
        match irq {
            160 => soc.write32(0x4000_d450, 1).unwrap(),
            39 => assert_eq!(soc.read8(0x4000_4824), Ok(7)),
            _ => soc.write32(0x4000_0010, 0).unwrap(),
        }
        soc.nvic.complete(source).unwrap();
    }
    assert_eq!(soc.select(false), Some(Exception::SysTick));
}

#[test]
fn warm_resets_keep_battery_powered_words_debug_settings_and_accumulated_causes() {
    let mut soc = Stm32h723::new(24_000_000);
    soc.write32(0x5802_44d0, 1 << 16).unwrap();
    soc.write32(0x5802_4800, 0xc100).unwrap();
    soc.write32(0x5800_40cc, 42).unwrap();
    soc.write32(0x5c00_1054, 1 << 18).unwrap();
    soc.write16(0x5800_4800, 0xcccc).unwrap();
    soc.halted = true;
    assert!(!soc.advance_lsi_cycles(16384));
    soc.halted = false;
    assert!(soc.advance_lsi_cycles(16384));
    assert_eq!(soc.read32(0x5800_40cc), Ok(42));
    assert_eq!(soc.read32(0x5c00_1054), Ok(1 << 18));
    assert_ne!(soc.read32(0x5802_44d0).unwrap() & (1 << 26), 0);
    soc.write32(0xe000_ed0c, 0x05fa_0300).unwrap();
    assert_eq!(soc.read32(0xe000_ed0c), Ok(0xfa05_0300));
    soc.write32(0xe000_ed0c, 0x05fa_0004).unwrap();
    assert_eq!(soc.read32(0xe000_ed0c), Ok(0xfa05_0000));
    soc.warm_reset(ResetCause::WindowWatchdog);
    assert_eq!(soc.read32(0x5802_4530).unwrap() & 0x1500_0000, 0x1500_0000);
    assert_eq!(soc.read32(0x5800_40cc), Ok(42));
}

#[test]
fn gated_startup_devices_use_their_own_register_windows_and_access_widths() {
    let mut soc = Stm32h723::with_peers(0, NoTarget, [|x| x ^ 0xff, |x| x, |_| 0x44]);
    for (addr, enr, bit, reset) in [
        (0x4802_1804, 0x5802_44dc, 6, 0),
        (0x4000_8400, 0x5802_44ec, 1, 0x2000),
        (0x5200_b404, 0x5802_44d4, 21, 0x0301_0111),
        (0x5200_5000, 0x5802_44d4, 14, 0),
        (0x4000_5400, 0x5802_44e8, 21, 0),
        (0x4002_2000, 0x5802_44d8, 5, 0),
        (0x4004_0010, 0x5802_44d8, 25, 1 << 31),
        (0x4001_002c, 0x5802_44f0, 0, 65535),
        (0x4000_0c2c, 0x5802_44e8, 3, u32::MAX),
        (0x4000_182c, 0x5802_44e8, 6, 65535),
    ] {
        assert_eq!(soc.read32(addr), Err(RegisterError::State), "{addr:x}");
        let old = soc.read32(enr).unwrap();
        soc.write32(enr, old | (1 << bit)).unwrap();
        assert_eq!(soc.read32(addr), Ok(reset), "{addr:x}");
    }
    soc.write32(0x4802_1800, 4).unwrap();
    assert_eq!(soc.read32(0x4802_1804), Ok(1));
    assert_eq!(soc.read16(0x4802_1808), Err(RegisterError::Access));
    assert_eq!(soc.read32(0x4802_1808), Ok(1015568748));
    soc.write32(0x5802_4484, 64).unwrap();
    soc.write32(0x5802_4484, 0).unwrap();
    assert_eq!(soc.read32(0x4802_1804), Ok(0));
    soc.write32(0x5802_4450, 4 << 12).unwrap();
    soc.write32(0x5802_44e8, 0xc000).unwrap();
    soc.write32(0x5802_44f0, 0x1000).unwrap();
    for (base, miso) in [
        (0x4001_3000, 0xed),
        (0x4000_3800, 0x12),
        (0x4000_3c00, 0x44),
    ] {
        soc.write32(base + 12, 1 << 22).unwrap();
        soc.write32(base, 1).unwrap();
        soc.write8(base + 32, 0x12).unwrap();
        soc.write32(base, 0x201).unwrap();
        soc.advance_us(1);
        assert_eq!(soc.read8(base + 48), Ok(miso));
    }
    assert_eq!(soc.read32(0xffff_ffff), Err(RegisterError::Access));
    assert_eq!(soc.read16(0x5802_4401), Err(RegisterError::Access));
    assert_eq!(soc.read32(0x4002_0840), Err(RegisterError::Access));
}

#[test]
fn i2c1_routes_events_to_irq_31_and_errors_to_irq_32() {
    let mut soc = Stm32h723::new(0);
    soc.write32(0x5802_44e8, 1 << 21).unwrap(); // I2C1EN
    soc.write32(0xe000_e100, 1 << 31).unwrap(); // NVIC enable IRQ 31 (I2C1_EV)
    soc.write32(0xe000_e104, 1 << 0).unwrap(); // NVIC enable IRQ 32 (I2C1_ER)
    soc.write32(0x4000_5400, 0x91).unwrap(); // PE | NACKIE | ERRIE

    soc.i2c.inject_bus_error();
    assert_eq!(soc.select(false), Some(Exception::External(32)));
    assert_eq!(soc.read32(0xe000_e200), Ok(0));
    assert_eq!(soc.read32(0xe000_e204), Ok(1));
    soc.write32(0x4000_541c, 1 << 8).unwrap(); // BERRCF
    soc.write32(0xe000_e284, 1).unwrap(); // clear NVIC pending IRQ 32
    assert_eq!(soc.select(false), None);

    // Address NACK on NoTarget raises NACKF -> I2C1_EV (IRQ 31), not I2C1_ER (IRQ 32).
    soc.write32(0x4000_5404, 0x0201_206c).unwrap();
    assert_eq!(soc.select(false), Some(Exception::External(31)));
    assert_eq!(soc.read32(0xe000_e200), Ok(1 << 31));
    assert_eq!(soc.read32(0xe000_e204), Ok(0));
}

#[test]
fn soc_wires_crc_syscfg_csi_bdrst_tim2_halfword_basepri_and_fdcan_read64() {
    let mut soc = Stm32h723::new(0);

    // CRC at 0x5802_4c00 is gated by AHB4ENR bit 19 and reset by AHB4RSTR bit 19.
    assert_eq!(soc.read32(0x5802_4c14), Err(RegisterError::State));
    soc.write32(0x5802_44e0, 1 << 19).unwrap();
    assert_eq!(soc.read32(0x5802_4c14), Ok(0x04c1_1db7));
    soc.write32(0x5802_4c04, 0x5a).unwrap();
    soc.write32(0x5802_4488, 1 << 19).unwrap();
    soc.write32(0x5802_4488, 0).unwrap();
    assert_eq!(soc.read32(0x5802_4c04), Ok(0));

    // SYSCFG_CCCSR.READY tracks RCC.CR.CSION and SYSCFG_UR18 reads 0.
    soc.write32(0x5802_44f4, 0x1_0002).unwrap();
    assert_eq!(soc.read32(0x5800_0748), Ok(0));
    soc.write32(0x5800_0420, 1).unwrap();
    assert_eq!(soc.read32(0x5800_0420).unwrap() & (1 << 8), 0);
    soc.write32(0x5802_4400, 1 | (1 << 7)).unwrap(); // HSION | CSION
    assert_ne!(soc.read32(0x5800_0420).unwrap() & (1 << 8), 0);
    soc.write32(0x5802_449c, 2).unwrap(); // SYSCFGRST
    soc.write32(0x5802_449c, 0).unwrap();
    assert_eq!(soc.read32(0x5800_0420), Ok(0));

    // RCC_BDCR.BDRST clears RTC backup words when DBP=1.
    let pwr_cr1 = soc.read32(0x5802_4800).unwrap();
    soc.write32(0x5802_4800, pwr_cr1 | (1 << 8)).unwrap(); // PWR_CR1.DBP
    soc.write32(0x5800_4050, 0xdead_beef).unwrap();
    assert_eq!(soc.read32(0x5800_4050), Ok(0xdead_beef));
    soc.write32(0x5802_4470, 1 << 16).unwrap(); // BDRST
    soc.write32(0x5802_4470, 0).unwrap();
    assert_eq!(soc.read32(0x5800_4050), Ok(0));

    // TIM2 halfword PSC access and PWM output inspection.
    soc.write32(0x5802_44e8, 1 | (1 << 1)).unwrap(); // TIM2EN | TIM3EN
    soc.write16(0x4000_0028, 127).unwrap();
    assert_eq!(soc.read16(0x4000_0028), Ok(127));
    assert!(!soc.pwm_output(0x4000_0400, 1).unwrap().enabled);

    // NVIC SHPR1/SHPR2 + BASEPRI masking via select_masked.
    soc.write32(0xe000_ed18, 0x0040_2010).unwrap();
    assert_eq!(soc.read32(0xe000_ed18), Ok(0x0040_2010));
    soc.write8(0xe000_e406, 0x40).unwrap(); // IRQ 6 priority 0x40
    soc.write32(0xe000_e100, 1 << 6).unwrap();
    soc.nvic.pend(Exception::External(6)).unwrap();
    assert_eq!(soc.select_masked(false, false, 0x40), None);
    assert_eq!(
        soc.select_masked(false, false, 0x50),
        Some(Exception::External(6))
    );

    // FDCAN message RAM 64-bit access.
    soc.write32(0x5802_44ec, 1 << 8).unwrap(); // FDCANEN
    soc.write64(0x4000_ac00, 0x1122_3344_5566_7788).unwrap();
    assert_eq!(soc.read64(0x4000_ac00), Ok(0x1122_3344_5566_7788));
}
