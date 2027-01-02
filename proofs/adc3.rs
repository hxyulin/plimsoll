//! RM0468 Rev 3 Table 242, §§29.4.6–17, 29.4.22–26, 29.6 and 29.7.1.
//! ADC3 12-bit internal channel extraction, ADEN/ADCAL gating, EOC/OVR flags and atomic rejection.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Adc3, RegisterError};

const ISR: u32 = 0x00;
const IER: u32 = 0x04;
const CR: u32 = 0x08;
const CFGR: u32 = 0x0c;
const SMPR1: u32 = 0x14;
const SMPR2: u32 = 0x18;
const SQR1: u32 = 0x30;
const DR: u32 = 0x40;
const CCR: u32 = 0x308;

const ADEN: u32 = 1;
const ADDIS: u32 = 2;
const ADSTART: u32 = 4;
const ADVREGEN: u32 = 1 << 28;
const DEEPPWD: u32 = 1 << 29;
const ADCAL: u32 = 1 << 31;
const ADRDY: u32 = 1;
const EOSMP: u32 = 2;
const EOC: u32 = 4;
const EOS: u32 = 8;
const OVR: u32 = 16;
const OVRMOD: u32 = 1 << 12;
const ALIGN: u32 = 1 << 15;

fn enabled_adc3(ccr: u32) -> Adc3 {
    let mut adc = Adc3::default();
    adc.write32(CCR, ccr).unwrap();
    adc.write32(CR, ADVREGEN).unwrap();
    adc.write32(CR, ADVREGEN | ADEN).unwrap();
    adc
}

#[kani::proof]
#[kani::unwind(5)]
fn internal_channel_conversion_enforces_ccr_gating_and_extracts_bits() {
    let ch: u32 = kani::any();
    kani::assume((16..=18).contains(&ch));
    let raw: u16 = kani::any();
    kani::assume(raw <= 4095);
    let res_sel: u32 = kani::any();
    kani::assume(res_sel <= 3);
    let left_align: bool = kani::any();
    let ccr_enables: u32 = (kani::any::<u32>() & 7) << 22;

    let mut adc = enabled_adc3(ccr_enables);
    match ch {
        16 => adc.set_vbat_quarter_raw(raw).unwrap(),
        17 => adc.set_vsense_raw(raw).unwrap(),
        _ => adc.set_vrefint_raw(raw).unwrap(),
    }
    let cfgr = (1 << 31) | (res_sel << 3) | if left_align { ALIGN } else { 0 };
    adc.write32(CFGR, cfgr).unwrap();
    adc.write32(SQR1, ch << 6).unwrap();

    let needed_bit = match ch {
        16 => 1 << 24,
        17 => 1 << 23,
        _ => 1 << 22,
    };
    let enabled_in_ccr = ccr_enables & needed_bit != 0;
    let start = adc.write32(CR, ADVREGEN | ADSTART);
    assert_eq!(start.is_ok(), enabled_in_ccr);
    if !enabled_in_ccr {
        assert_eq!(start, Err(RegisterError::State));
        assert_eq!(adc.complete_conversion(), Err(RegisterError::State));
        return;
    }

    adc.complete_conversion().unwrap();
    assert_eq!(adc.read32(CR).unwrap() & ADSTART, 0);
    assert_eq!(
        adc.read32(ISR).unwrap() & (EOSMP | EOC | EOS | OVR),
        EOSMP | EOC | EOS
    );

    let bits = 12 - 2 * res_sel;
    let mut expected = u32::from(raw) >> (12 - bits);
    if left_align {
        expected <<= if bits == 6 { 2 } else { 16 - bits };
    }
    assert_eq!(adc.read32(DR), Ok(expected));
    // Reading DR clears EOC alone while retaining EOSMP and EOS.
    assert_eq!(adc.read32(ISR).unwrap() & (EOSMP | EOC | EOS), EOSMP | EOS);
}

#[kani::proof]
#[kani::unwind(39)] // Equality compares the 38 bytes of channel samples.
fn enable_and_calibration_require_advregen_and_reject_invalid_transitions() {
    let mut adc = Adc3::default();
    assert_eq!(adc.read32(CR), Ok(DEEPPWD));

    // Cannot set ADVREGEN and DEEPPWD together.
    let reset = adc;
    assert_eq!(
        adc.write32(CR, ADVREGEN | DEEPPWD),
        Err(RegisterError::Configuration)
    );
    assert_eq!(adc, reset);

    // ADEN and ADCAL both fail while DEEPPWD=1 or before ADVREGEN was previously latched.
    let cmd = if kani::any() { ADEN } else { ADCAL };
    let with_vreg = if kani::any() { ADVREGEN } else { 0 };
    assert_eq!(adc.write32(CR, with_vreg | cmd), Err(RegisterError::State));
    assert_eq!(adc, reset);

    // Exit deep power-down and enable voltage regulator.
    adc.write32(CR, ADVREGEN).unwrap();
    let vreg_only = adc;

    // Cannot calibrate and enable in the same write.
    assert_eq!(
        adc.write32(CR, ADVREGEN | ADEN | ADCAL),
        Err(RegisterError::State)
    );
    assert_eq!(adc, vreg_only);

    // Calibration completes synchronously without setting ADEN or ADRDY.
    adc.write32(CR, ADVREGEN | ADCAL).unwrap();
    assert_eq!(adc.read32(CR), Ok(ADVREGEN));
    assert_eq!(adc.read32(ISR).unwrap() & ADRDY, 0);

    // Enabling sets ADEN and ADRDY.
    adc.write32(CR, ADVREGEN | ADEN).unwrap();
    assert_eq!(adc.read32(CR), Ok(ADVREGEN | ADEN));
    assert_eq!(adc.read32(ISR).unwrap() & ADRDY, ADRDY);

    // While ADEN=1, calibration and dropping ADVREGEN are rejected atomically.
    let running = adc;
    let bad = if kani::any() {
        ADVREGEN | ADCAL
    } else if kani::any() {
        DEEPPWD
    } else {
        0
    };
    assert_eq!(adc.write32(CR, bad), Err(RegisterError::State));
    assert_eq!(adc, running);

    // ADDIS disables cleanly while preserving ADVREGEN.
    adc.write32(CR, ADVREGEN | ADDIS).unwrap();
    assert_eq!(adc.read32(CR), Ok(ADVREGEN));
}

#[kani::proof]
#[kani::unwind(5)]
fn overrun_sets_ovr_respects_ovrmod_and_gates_dma_request() {
    let ch0: u8 = kani::any();
    let ch1: u8 = kani::any();
    kani::assume(ch0 < 16 && ch1 < 16 && ch0 != ch1);
    let s0: u16 = kani::any();
    let s1: u16 = kani::any();
    kani::assume(s0 <= 4095 && s1 <= 4095);
    let ovrmod: bool = kani::any();
    let read_first: bool = kani::any();

    let mut adc = enabled_adc3(0);
    adc.set_channel(ch0, s0).unwrap();
    adc.set_channel(ch1, s1).unwrap();
    let cfgr = (1 << 31) | 1 | if ovrmod { OVRMOD } else { 0 };
    adc.write32(CFGR, cfgr).unwrap();
    adc.write32(SQR1, 1 | (u32::from(ch0) << 6) | (u32::from(ch1) << 12))
        .unwrap();
    adc.write32(CR, ADVREGEN | ADSTART).unwrap();

    adc.complete_conversion().unwrap();
    assert_eq!(adc.read32(ISR).unwrap() & (EOC | EOS | OVR), EOC);
    assert!(adc.dma_request());
    if read_first {
        assert_eq!(adc.read32(DR), Ok(u32::from(s0)));
        assert!(!adc.dma_request());
    }

    adc.complete_conversion().unwrap();
    let isr = adc.read32(ISR).unwrap();
    assert_eq!(isr & (EOC | EOS), EOC | EOS);
    assert_eq!(isr & OVR != 0, !read_first);
    assert_eq!(adc.dma_request(), read_first);

    // Clearing OVR restores DMA request while EOC remains set.
    if !read_first {
        adc.write32(ISR, OVR).unwrap();
        assert_eq!(adc.read32(ISR).unwrap() & OVR, 0);
        assert!(adc.dma_request());
    }
    let expected = if read_first || ovrmod { s1 } else { s0 };
    assert_eq!(adc.read32(DR), Ok(u32::from(expected)));
    assert_eq!(adc.read32(ISR).unwrap() & (EOC | EOS), EOS);
}

#[kani::proof]
#[kani::unwind(39)] // Equality compares the 38 bytes of channel samples.
fn invalid_and_busy_accesses_are_atomic() {
    // While disabled, PCSEL (0x1c) is unsupported and config writes other than CCR fail atomically.
    let mut adc = Adc3::default();
    let disabled = adc;
    assert_eq!(adc.write32(0x1c, kani::any()), Err(RegisterError::Access));
    assert_eq!(adc.read32(0x1c), Err(RegisterError::Access));
    assert_eq!(adc, disabled);

    let dis_off: u32 = match kani::any::<u8>() % 5 {
        0 => IER,
        1 => CFGR,
        2 => SMPR1,
        3 => SMPR2,
        _ => SQR1,
    };
    assert!(adc.write32(dis_off, 0).is_err());
    assert_eq!(adc, disabled);

    // While enabled and idle, modifying CCR clock bits [21:16] or choosing channel > 18 fails.
    adc = enabled_adc3(0);
    let idle = adc;
    let bad_clk = (kani::any::<u32>() & 0x3f) << 16;
    kani::assume(bad_clk != 0);
    assert!(adc.write32(CCR, bad_clk).is_err());
    assert_eq!(adc, idle);

    let bad_ch: u32 = kani::any();
    kani::assume((19..=31).contains(&bad_ch));
    assert_eq!(
        adc.write32(SQR1, bad_ch << 6),
        Err(RegisterError::Configuration)
    );
    assert_eq!(adc, idle);

    // While converting (ADSTART=1), every config register write fails atomically.
    adc.write32(CR, ADVREGEN | ADSTART).unwrap();
    let busy = adc;
    let busy_off: u32 = match kani::any::<u8>() % 6 {
        0 => IER,
        1 => CFGR,
        2 => SMPR1,
        3 => SMPR2,
        4 => SQR1,
        _ => CCR,
    };
    assert!(adc.write32(busy_off, kani::any()).is_err());
    assert_eq!(adc, busy);
}
