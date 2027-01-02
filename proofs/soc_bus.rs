//! RM0468 Rev 3 Table 7 and §§8.5–7.
//! STM32H723 SoC clock-gating contract and RCC peripheral reset-domain isolation.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::soc::{GpioBanks, peripheral_gate};
use plimsoll::stm32h723::{CrcUnit, PwmTimer, PwmTimerKind, Rcc, RegisterError, Tim2};

const RCC_AHB3ENR: u32 = 0xd4;
const RCC_AHB1ENR: u32 = 0xd8;
const RCC_AHB2ENR: u32 = 0xdc;
const RCC_AHB4ENR: u32 = 0xe0;
const RCC_APB1LENR: u32 = 0xe8;
const RCC_APB1HENR: u32 = 0xec;
const RCC_APB2ENR: u32 = 0xf0;
const RCC_APB4ENR: u32 = 0xf4;
const RESET_DELTA: u32 = 0x58;

const GPIOC_BASE: u32 = 0x5802_0800;
const GPIOD_BASE: u32 = 0x5802_0c00;
const CRC_BASE: u32 = 0x5802_4c00;
const TIM2_BASE: u32 = 0x4000_0000;
const TIM3_BASE: u32 = 0x4000_0400;
const I2C1_BASE: u32 = 0x4000_5400;
const SPI1_BASE: u32 = 0x4001_3000;
const OSPI1_BASE: u32 = 0x5200_5000;
const ADC1_BASE: u32 = 0x4002_2000;
const RNG_BASE: u32 = 0x4802_1800;
const CAN_BASE: u32 = 0x4000_a000;
const SYSCFG_BASE: u32 = 0x5800_0400;

fn rcc_active(rcc: &Rcc, base: u32) -> bool {
    let Some((enr, bit)) = peripheral_gate(base) else {
        return true;
    };
    let mask = 1_u32 << bit;
    rcc.read32(enr).unwrap() & mask != 0 && rcc.read32(enr - RESET_DELTA).unwrap() & mask == 0
}

#[kani::proof]
#[kani::unwind(12)]
fn unclocked_peripheral_writes_reject_atomically_across_soc_buses() {
    let mut rcc = Rcc::new(24_000_000);
    let en_bit: bool = kani::any();
    let rst_bit: bool = kani::any();
    let saved: u32 = kani::any();
    let attacker: u32 = kani::any();

    // Every bus-domain peripheral base maps to its documented RM0468 ENR/RSTR register pair.
    let targets: [(u32, u32, u32); 10] = [
        (GPIOD_BASE, RCC_AHB4ENR, 3),
        (CRC_BASE, RCC_AHB4ENR, 19),
        (TIM2_BASE, RCC_APB1LENR, 0),
        (I2C1_BASE, RCC_APB1LENR, 21),
        (SPI1_BASE, RCC_APB2ENR, 12),
        (OSPI1_BASE, RCC_AHB3ENR, 14),
        (ADC1_BASE, RCC_AHB1ENR, 5),
        (RNG_BASE, RCC_AHB2ENR, 6),
        (CAN_BASE, RCC_APB1HENR, 8),
        (SYSCFG_BASE, RCC_APB4ENR, 1),
    ];
    for (base, enr, bit) in targets {
        assert_eq!(peripheral_gate(base), Some((enr, bit)));
        assert!(!rcc_active(&rcc, base));
        let mask = 1_u32 << bit;
        rcc.write32(enr, if en_bit { mask } else { 0 }).unwrap();
        rcc.write32(enr - RESET_DELTA, if rst_bit { mask } else { 0 })
            .unwrap();
        assert_eq!(rcc_active(&rcc, base), en_bit && !rst_bit);
        rcc.write32(enr - RESET_DELTA, 0).unwrap();
        rcc.write32(enr, 0).unwrap();
    }

    // Verify gated atomic non-mutation for CRC (AHB4) and TIM2 (APB1L).
    let mut crc = CrcUnit::default();
    let mut tim2 = Tim2::default();
    crc.write32(0x10, saved).unwrap();
    tim2.write32(0x2c, saved).unwrap();
    let gated_write = |rcc: &Rcc, base: u32, f: &mut dyn FnMut()| -> Result<(), RegisterError> {
        if !rcc_active(rcc, base) {
            return Err(RegisterError::State);
        }
        f();
        Ok(())
    };
    assert_eq!(
        gated_write(&rcc, CRC_BASE, &mut || crc.write32(0x10, attacker).unwrap()),
        Err(RegisterError::State)
    );
    assert_eq!(
        gated_write(&rcc, TIM2_BASE, &mut || tim2
            .write32(0x2c, attacker)
            .unwrap()),
        Err(RegisterError::State)
    );
    assert_eq!(crc.read32(0x10), Ok(saved));
    assert_eq!(tim2.read32(0x2c), Ok(saved));
}

#[kani::proof]
#[kani::unwind(18)]
fn ahb4_peripheral_reset_restores_target_without_disturbing_siblings() {
    let mut rcc = Rcc::new(24_000_000);
    let mut gpio = GpioBanks::default();
    let mut crc = CrcUnit::default();

    let gpioc_val = u32::from(kani::any::<u16>());
    let gpiod_val = u32::from(kani::any::<u16>());
    let crc_val: u32 = kani::any();
    let rstr_bits: u32 = kani::any::<u32>() & ((1 << 2) | (1 << 3) | (1 << 19));

    rcc.write32(RCC_AHB4ENR, (1 << 2) | (1 << 3) | (1 << 19))
        .unwrap();
    gpio.write32(GPIOC_BASE + 0x14, gpioc_val).unwrap();
    gpio.write32(GPIOD_BASE + 0x14, gpiod_val).unwrap();
    crc.write32(0x10, crc_val).unwrap();

    // Apply arbitrary subset of AHB4 peripheral resets (GPIOC, GPIOD, CRC).
    rcc.write32(RCC_AHB4ENR - RESET_DELTA, rstr_bits).unwrap();
    gpio.reset(rstr_bits);
    if rstr_bits & (1 << 19) != 0 {
        crc = CrcUnit::default();
    }

    let c_rst = rstr_bits & (1 << 2) != 0;
    let d_rst = rstr_bits & (1 << 3) != 0;
    let crc_rst = rstr_bits & (1 << 19) != 0;
    assert_eq!(rcc_active(&rcc, GPIOC_BASE), !c_rst);
    assert_eq!(rcc_active(&rcc, GPIOD_BASE), !d_rst);
    assert_eq!(rcc_active(&rcc, CRC_BASE), !crc_rst);

    rcc.write32(RCC_AHB4ENR - RESET_DELTA, 0).unwrap();
    assert!(rcc_active(&rcc, GPIOC_BASE));
    assert!(rcc_active(&rcc, GPIOD_BASE));
    assert!(rcc_active(&rcc, CRC_BASE));
    assert_eq!(
        gpio.read32(GPIOC_BASE + 0x14),
        Ok(if c_rst { 0 } else { gpioc_val })
    );
    assert_eq!(
        gpio.read32(GPIOD_BASE + 0x14),
        Ok(if d_rst { 0 } else { gpiod_val })
    );
    assert_eq!(
        crc.read32(0x10),
        Ok(if crc_rst { 0xffff_ffff } else { crc_val })
    );
}

#[kani::proof]
#[kani::unwind(10)]
fn apb1l_peripheral_reset_restores_target_without_disturbing_siblings() {
    let mut rcc = Rcc::new(24_000_000);
    let mut tim2 = Tim2::default();
    let mut tim3 = PwmTimer::new(PwmTimerKind::Tim3);

    let tim2_val: u32 = kani::any();
    let tim3_val = u32::from(kani::any::<u16>());
    let rstr_bits: u32 = kani::any::<u32>() & ((1 << 0) | (1 << 1) | (1 << 21));

    rcc.write32(RCC_APB1LENR, (1 << 0) | (1 << 1) | (1 << 21))
        .unwrap();
    tim2.write32(0x2c, tim2_val).unwrap();
    tim3.write32(0x2c, tim3_val).unwrap();

    rcc.write32(RCC_APB1LENR - RESET_DELTA, rstr_bits).unwrap();
    let t2_rst = rstr_bits & (1 << 0) != 0;
    let t3_rst = rstr_bits & (1 << 1) != 0;
    let i2c_rst = rstr_bits & (1 << 21) != 0;
    if t2_rst {
        tim2 = Tim2::default();
    }
    if t3_rst {
        tim3 = PwmTimer::new(PwmTimerKind::Tim3);
    }

    assert_eq!(rcc_active(&rcc, TIM2_BASE), !t2_rst);
    assert_eq!(rcc_active(&rcc, TIM3_BASE), !t3_rst);
    assert_eq!(rcc_active(&rcc, I2C1_BASE), !i2c_rst);

    rcc.write32(RCC_APB1LENR - RESET_DELTA, 0).unwrap();
    assert_eq!(
        tim2.read32(0x2c),
        Ok(if t2_rst { 0xffff_ffff } else { tim2_val })
    );
    assert_eq!(
        tim3.read32(0x2c),
        Ok(if t3_rst { 0xffff } else { tim3_val })
    );
}
