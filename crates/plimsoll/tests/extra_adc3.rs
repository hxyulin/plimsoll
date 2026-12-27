//! RM0468 Rev 3 Table 242, §§29.4.6–17, 29.4.22–26, 29.4.31–33, 29.6 and 29.7.1.
//! Silicon revision Z per ES0491 Rev 9 §§2.10.7–10.

use plimsoll::stm32h723::{RegisterError, extra::Adc3};

fn enabled() -> Adc3 {
    let mut adc = Adc3::default();
    adc.write32(8, 0x1000_0000).unwrap();
    adc.write32(8, 0x9000_0000).unwrap();
    adc.write32(8, 0x1000_0001).unwrap();
    adc
}

#[test]
fn each_internal_source_requires_its_own_common_control_bit() {
    assert_eq!(Adc3::IRQ, 127);
    assert_eq!(Adc3::VREFINT_CAL, 0x1ff1_e860);
    assert_eq!(Adc3::TS_CAL1, 0x1ff1_e820);
    assert_eq!(Adc3::TS_CAL2, 0x1ff1_e840);
    for (channel, enable, expected) in [
        (16, 0x0100_0000, 1),
        (17, 0x0080_0000, 2048),
        (18, 0x0040_0000, 4095),
    ] {
        let mut adc = enabled();
        adc.set_vbat_quarter_raw(1).unwrap();
        adc.set_vsense_raw(2048).unwrap();
        adc.set_vrefint_raw(4095).unwrap();
        adc.write32(0x30, channel << 6).unwrap();
        adc.write32(0x308, 0x01c0_0000 ^ enable).unwrap();
        let before = adc;
        assert_eq!(adc.write32(8, 0x1000_0005), Err(RegisterError::State));
        assert_eq!(adc, before);
        adc.write32(0x308, enable).unwrap();
        adc.write32(8, 0x1000_0005).unwrap();
        adc.complete_conversion().unwrap();
        assert_eq!(adc.read32(0x40), Ok(expected));
    }
}

#[test]
fn four_ranks_sample_at_completion_and_only_the_last_sets_eos() {
    let mut adc = enabled();
    adc.write32(4, 4).unwrap();
    adc.write32(0x0c, 0x8000_0003).unwrap();
    adc.write32(0x30, 3 | 15 << 12 | 7 << 18 | 18 << 24)
        .unwrap();
    assert_eq!(adc.write32(8, 0x1000_0005), Err(RegisterError::State));
    adc.write32(0x308, 1 << 22).unwrap();
    adc.write32(8, 0x1000_0005).unwrap();
    adc.set_channel(0, 12).unwrap();
    adc.set_channel(15, 25).unwrap();
    adc.set_channel(7, 58).unwrap();
    adc.set_vrefint_raw(2026).unwrap();
    for (index, sample) in [12, 25, 58, 2026].into_iter().enumerate() {
        adc.complete_conversion().unwrap();
        assert!(adc.dma_request());
        assert!(adc.interrupt_pending());
        assert_eq!(adc.read32(0), Ok(if index == 3 { 15 } else { 7 }));
        assert_eq!(adc.read32(0x40), Ok(sample));
        assert!(!adc.interrupt_pending());
        assert!(!adc.dma_request());
    }
    assert_eq!(adc.read32(8), Ok(0x1000_0001));
    assert_eq!(adc.read32(0), Ok(11));
    adc.write32(0, 11).unwrap();
    assert_eq!(adc.read32(0), Ok(0));
    assert_eq!(adc.complete_conversion(), Err(RegisterError::State));
}

#[test]
fn resolution_and_alignment_select_the_most_significant_input_bits() {
    for (res, right, left) in [
        (0, 0xabc, 0xabc0),
        (8, 0x2af, 0xabc0),
        (16, 0xab, 0xab00),
        (24, 0x2a, 0xa8),
    ] {
        let mut adc = enabled();
        adc.set_channel(0, 0xabc).unwrap();
        for (alignment, result) in [(0, right), (0x8000, left)] {
            adc.write32(0x0c, res | alignment).unwrap();
            adc.write32(8, 0x1000_0005).unwrap();
            adc.complete_conversion().unwrap();
            assert_eq!(adc.read32(0x40), Ok(result));
        }
    }
}

#[test]
fn a_continuous_overrun_preserves_or_replaces_data_and_blocks_dma() {
    for (mode, expected) in [(0, 41), (0x1000, 42)] {
        let mut adc = enabled();
        adc.write32(0x0c, 0x2003 | mode).unwrap();
        adc.write32(8, 0x1000_0005).unwrap();
        for raw in [41, 42] {
            adc.set_channel(0, raw).unwrap();
            adc.complete_conversion().unwrap();
        }
        assert_eq!(adc.read32(0), Ok(31));
        assert!(!adc.dma_request());
        adc.write32(8, 0x1000_0015).unwrap();
        assert_eq!(adc.read32(0x40), Ok(expected));
        assert_eq!(adc.complete_conversion(), Err(RegisterError::State));
    }
}

#[test]
fn adc3_rejects_adc1_preselection_and_invalid_inputs_without_mutation() {
    let mut adc = Adc3::default();
    let before = adc;
    assert_eq!(adc.read32(8), Ok(0x2000_0000));
    assert_eq!(adc.read32(12), Ok(0x8000_0000));
    assert_eq!(adc.read32(0x308), Ok(0));
    assert_eq!(adc.write32(8, 0x1000_0001), Err(RegisterError::State));
    assert_eq!(adc.write32(0x1c, 1), Err(RegisterError::Access));
    assert_eq!(adc.write32(0x30, 1 << 6), Err(RegisterError::State));
    assert_eq!(adc.write32(0x30, 4), Err(RegisterError::Configuration));
    assert_eq!(adc.set_channel(16, 1), Err(RegisterError::Configuration));
    assert_eq!(adc.set_vrefint_raw(4096), Err(RegisterError::Configuration));
    assert_eq!(adc, before);
}

#[test]
fn each_external_channel_converts_without_preselection_and_configuration_locks_during_sampling() {
    let mut adc = enabled();
    let before = adc;
    assert_eq!(
        adc.write32(0x30, 19 << 6),
        Err(RegisterError::Configuration)
    );
    assert_eq!(adc.write32(0x308, 1 << 16), Err(RegisterError::State));
    assert_eq!(adc, before);
    for input in 0..16 {
        adc.set_channel(input, 100 + u16::from(input)).unwrap();
        adc.write32(0x30, u32::from(input) << 6).unwrap();
        adc.write32(8, 0x1000_0005).unwrap();
        let started = adc;
        assert_eq!(adc.write32(0x30, 0), Err(RegisterError::State));
        assert_eq!(adc.write32(0x0c, 8), Err(RegisterError::State));
        assert_eq!(adc, started);
        adc.complete_conversion().unwrap();
        assert_eq!(adc.read32(0x40), Ok(100 + u32::from(input)));
    }
}
