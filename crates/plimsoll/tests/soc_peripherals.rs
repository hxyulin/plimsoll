//! RM0468 Rev 3 Tables 7, 90, 118, 140 and §§11, 15, 17, 53, 61.
//! DS13313 Rev 5 Table 8. PM0253 Rev 6 §§4.3, 4.5, 4.6.

use plimsoll::stm32h723::soc::{
    CacheHazard, DmaController, DmaMemory, FdcanBank, GpioBanks, MpuAccess, PinLevel, SerialBank,
    SystemBlock,
};
use plimsoll::stm32h723::{CanFrame, CanLevel, RegisterError, RxEvent};

#[test]
fn each_port_resolves_pulls_and_drivers_and_rejects_a_contended_sample() {
    let mut gpio = GpioBanks::default();
    assert_eq!(gpio.read32(0x5802_0000), Ok(0xabff_ffff));
    assert_eq!(gpio.read32(0x5802_0400), Ok(0xffff_febf));
    for port in 0..8 {
        let base = 0x5802_0000 + u32::from(port) * 0x400;
        gpio.write32(base, 1).unwrap();
        gpio.write32(base + 12, 9).unwrap();
        assert_eq!(gpio.level(port, 1), Ok(PinLevel::Low));
        gpio.set_external(port, 0, Some(true)).unwrap();
        assert_eq!(gpio.level(port, 0), Ok(PinLevel::Contention));
        assert_eq!(gpio.read32(base + 16), Err(RegisterError::State));
        gpio.write32(base + 24, 0x10001).unwrap();
        gpio.write32(base + 4, 1).unwrap();
        gpio.set_external(port, 0, None).unwrap();
        assert_eq!(gpio.read32(base + 16), Ok(1));
        gpio.set_external(port, 0, Some(false)).unwrap();
        assert_eq!(gpio.read32(base + 16), Ok(0));
        gpio.write32(base + 0x24, 7 << 28).unwrap();
        gpio.write32(base, 2 << 30).unwrap();
        assert!(gpio.is_routed(port, 15, 7));
    }
    assert_eq!(gpio.read32(0x5802_2000), Err(RegisterError::Access));
}

#[derive(Default)]
struct Memory([u8; 8]);
impl DmaMemory for Memory {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        let i = addr.wrapping_sub(0x2400_0000) as usize;
        let Some(bytes) = self.0.get(i..i + dst.len()) else {
            return false;
        };
        dst.copy_from_slice(bytes);
        true
    }
    fn write(&mut self, addr: u32, src: &[u8]) -> bool {
        let i = addr.wrapping_sub(0x3000_0000) as usize;
        let Some(bytes) = self.0.get_mut(i..i + src.len()) else {
            return false;
        };
        bytes.copy_from_slice(src);
        true
    }
}

#[test]
fn every_stream_routes_halfwords_and_raises_its_own_completion_interrupt() {
    let mut dma = DmaController::default();
    let mut mem = Memory([1, 2, 3, 4, 0, 0, 0, 0]);
    for (i, irq) in [
        11, 12, 13, 14, 15, 16, 17, 47, 56, 57, 58, 59, 60, 68, 69, 70,
    ]
    .into_iter()
    .enumerate()
    {
        let n = i as u32;
        let base = 0x4002_0000 + (n / 8) * 0x400;
        let cr = base + 16 + 24 * (n % 8);
        dma.write32(0x4002_0800 + 4 * n, 24).unwrap();
        dma.write32(cr + 4, 2).unwrap();
        dma.write32(cr + 8, 0x4000_0438).unwrap();
        dma.write32(cr + 12, 0x2400_0000).unwrap();
        assert_eq!(dma.write32(cr, 0x841), Err(RegisterError::Configuration));
        dma.write32(cr, 0x2c51).unwrap();
        assert_eq!(dma.transmit(24, 0x4000_0438, 2, &mut mem), Ok(Some(0x201)));
        assert_eq!(dma.transmit(24, 0x4000_0438, 2, &mut mem), Ok(Some(0x403)));
        assert_eq!(dma.pending_irqs().collect::<Vec<_>>(), [irq]);
        let shift = [0, 6, 16, 22][i % 4];
        let flags = base + 4 * ((n % 8) / 4);
        assert_eq!(dma.read32(flags), Ok(0x30 << shift));
        dma.write32(flags + 8, 0x3d << shift).unwrap();
    }
}

#[test]
fn unmapped_memory_and_dtcm_stop_the_stream_without_advancing_ndtr() {
    struct AcceptAll;
    impl DmaMemory for AcceptAll {
        fn read(&mut self, _: u32, _: &mut [u8]) -> bool {
            panic!("DTCM reached memory")
        }
        fn write(&mut self, _: u32, _: &[u8]) -> bool {
            panic!("DTCM reached memory")
        }
    }
    for address in [0x2000_0000, 0x3000_1234] {
        let mut dma = DmaController::default();
        dma.write32(0x4002_083c, 45).unwrap();
        dma.write32(0x4002_04bc, 1).unwrap();
        dma.write32(0x4002_04c0, 0x4000_4824).unwrap();
        dma.write32(0x4002_04c4, address).unwrap();
        dma.write32(0x4002_04b8, 0x10_0005).unwrap();
        if address == 0x2000_0000 {
            assert!(dma.receive(45, 0x4000_4824, 1, 7, &mut AcceptAll).unwrap());
        } else {
            assert!(
                dma.receive(45, 0x4000_4824, 1, 7, &mut Memory::default())
                    .unwrap()
            );
        }
        assert_eq!(dma.read32(0x4002_0404), Ok(8 << 22));
        assert_eq!(dma.read32(0x4002_04bc), Ok(1));
        assert_eq!(dma.read32(0x4002_04b8).unwrap() & 1, 0);
        assert_eq!(dma.pending_irqs().next(), Some(70));
    }
}

#[test]
fn every_usart_has_independent_fifos_requests_and_irq_lines() {
    let mut serial = SerialBank::default();
    for (base, irq, request) in [
        (0x4001_1000, 37, 41),
        (0x4000_4400, 38, 43),
        (0x4000_4800, 39, 45),
        (0x4000_5000, 53, 65),
        (0x4000_7800, 82, 79),
        (0x4000_7c00, 83, 81),
        (0x4001_1800, 155, 116),
        (0x4001_1c00, 156, 118),
    ] {
        serial.write32(base + 12, 64).unwrap();
        serial.write32(base + 8, 0xc1).unwrap();
        serial.write32(base, 0x2000_003d).unwrap();
        for byte in 0..17 {
            serial.input(base, RxEvent::Byte(byte)).unwrap();
            serial.write32(base + 40, byte.into()).unwrap();
        }
        assert_eq!(serial.read32(base + 28).unwrap() & 0x0100_0008, 0x0100_0000);
        serial.input(base, RxEvent::Byte(17)).unwrap();
        assert_eq!(serial.write32(base + 40, 42), Err(RegisterError::State));
        assert_eq!(serial.read32(base + 28).unwrap() & 0x0100_00a8, 0x0100_0028);
        assert_eq!(serial.pending_irqs().collect::<Vec<_>>(), [irq]);
        assert_eq!(serial.dma_requests(base), Ok([Some(request), None]));
        for byte in 0..17 {
            assert_eq!(serial.read32(base + 36), Ok(byte))
        }
        serial.input(base, RxEvent::Idle).unwrap();
        serial.input(base, RxEvent::FramingError).unwrap();
        serial.input(base, RxEvent::Noise).unwrap();
        assert_eq!(serial.read32(base + 28).unwrap() & 31, 30);
        serial.write32(base + 32, 30).unwrap();
        assert_eq!(serial.pending_irqs().next(), None);
        serial.advance_samples(base, 17 * 160).unwrap();
        assert_eq!(serial.dma_requests(base), Ok([None, Some(request + 1)]));
        for byte in 0..17 {
            assert_eq!(serial.take_tx(base), Ok(Some(byte)))
        }
        assert_eq!(serial.take_tx(base), Ok(None));
    }
}
#[test]
fn even_parity_and_first_stop_errors_do_not_supply_dma_data() {
    let mut serial = SerialBank::default();
    let b = 0x4000_5000;
    serial.write32(b + 12, 100).unwrap();
    serial.write32(b + 4, 0x2000).unwrap();
    serial.write32(b + 8, 65).unwrap();
    serial.write32(b, 0x2000_1505).unwrap();
    serial.input(b, RxEvent::Frame8E2(0x802)).unwrap();
    assert_eq!(serial.read32(b + 28).unwrap() & 3, 3);
    assert_eq!(serial.dma_requests(b), Ok([None, None]));
    serial.input(b, RxEvent::Frame8E2(0xe02)).unwrap();
    assert_eq!(serial.read32(b + 36), Ok(1));
}
#[test]
fn driver_guard_times_bracket_a_whole_burst_in_both_polarities() {
    for (b, polarity) in [(0x4000_4400, false), (0x4000_4800, true)] {
        let mut serial = SerialBank::default();
        serial.write32(b + 12, 64).unwrap();
        serial
            .write32(b + 8, (1 << 14) | (u32::from(polarity) << 15))
            .unwrap();
        serial.write32(b, (3 << 21) | (5 << 16) | 9).unwrap();
        assert_eq!(serial.de_high(b), Ok(Some(polarity)));
        serial.write32(b + 40, 1).unwrap();
        serial.write32(b + 40, 2).unwrap();
        assert_eq!(serial.de_high(b), Ok(Some(!polarity)));
        serial.advance_samples(b, 162).unwrap();
        assert_eq!(serial.take_tx(b), Ok(None));
        serial.advance_samples(b, 161).unwrap();
        assert_eq!(serial.take_tx(b), Ok(Some(1)));
        assert_eq!(serial.take_tx(b), Ok(Some(2)));
        serial.advance_samples(b, 4).unwrap();
        assert_eq!(serial.de_high(b), Ok(Some(!polarity)));
        serial.advance_samples(b, 1).unwrap();
        assert_eq!(serial.de_high(b), Ok(Some(polarity)));
    }
}

fn frame(id: u16) -> CanFrame {
    CanFrame {
        id,
        data: vec![0x12, 0x34],
        fd: false,
        brs: false,
    }
}

#[test]
fn overlapping_can_rx_and_tx_elements_are_the_same_bytes() {
    let mut can = FdcanBank::default();
    assert_eq!(can.read32(0x4000_a800), Ok(0x1114_1218));
    for (i, base) in [0x4000_a000, 0x4000_a400, 0x4000_d400]
        .into_iter()
        .enumerate()
    {
        can.write32(base + 24, 3).unwrap();
        if i == 0 {
            can.write32(0x4000_a804, 0x10044).unwrap();
            assert_eq!(can.read32(0x4000_a804), Ok(0x10044));
        }
        can.write32(base + 0xa0, 0x0001_0100).unwrap();
        can.write32(base + 0xb0, 0x0001_0200).unwrap();
        can.write32(base + 0xc0, 0x0100_0100).unwrap();
        can.write32(base + 0x80, if i == 2 { 16 } else { 0 })
            .unwrap();
        can.write32(base + 0x54, 17).unwrap();
        can.write32(base + 0x58, 16).unwrap();
        can.write32(base + 0x5c, 3).unwrap();
        can.write32(base + 24, 0).unwrap();
        can.observe_bits(i as u8 + 1, CanLevel::Recessive, 11)
            .unwrap();
    }
    can.write32(0x4000_a4d0, 1).unwrap();
    assert_eq!(can.pending(2).unwrap().unwrap().id, 0);
    can.arbitrate(1, Some(&frame(321))).unwrap();
    assert_eq!(can.read32(0x4000_ad08), Ok(0x3412));
    assert_eq!(can.pending(2), Ok(Some(frame(321))));
    assert_eq!(can.arbitrate(2, None), Ok(Some(frame(321))));
    assert_eq!(can.arbitrate(3, Some(&frame(90))), Ok(None));
    assert_eq!(can.read32(0x4000_ae00), Ok(90 << 18));
    assert_eq!(can.pending_irqs().collect::<Vec<_>>(), [19, 160]);
    assert_eq!(can.read32(0x4000_d4b4).unwrap() & 127, 1);
    can.write32(0x4000_d4b8, 0).unwrap();
    assert_eq!(can.read32(0x4000_d4b4).unwrap() & 127, 0);
    can.write32(0x4000_d3fc, 42).unwrap();
    assert_eq!(can.read32(0x4000_d3fc), Ok(42));
    assert_eq!(can.write32(0x4000_d400, 42), Err(RegisterError::Access));
}

#[test]
fn a_can_fd_queue_retries_the_lowest_identifier_after_bus_off() {
    let mut can = FdcanBank::default();
    let b = 0x4000_d400;
    can.write32(b + 24, 3).unwrap();
    can.write32(b + 24, 0x303).unwrap();
    can.write32(b + 0xc0, 0x4200_0000).unwrap();
    can.write32(b + 0xc8, 7).unwrap();
    can.write32(b + 24, 0x300).unwrap();
    can.observe_bits(3, CanLevel::Recessive, 11).unwrap();
    can.write32(0x4000_ac00, 200 << 18).unwrap();
    can.write32(0x4000_ac48, 12 << 18).unwrap();
    can.write32(0x4000_ac4c, 0x003f_0000).unwrap();
    can.write32(0x4000_ac8c, 0x1234_5678).unwrap();
    can.write32(b + 0xd0, 3).unwrap();
    assert_eq!(can.read32(b + 0xc4), Ok(1 << 21));
    assert_eq!(
        can.arbitrate(3, Some(&frame(12))),
        Err(RegisterError::Configuration)
    );
    for _ in 0..32 {
        can.tx_bit_error(3).unwrap()
    }
    assert_ne!(can.read32(b + 0x44).unwrap() & 128, 0);
    can.write32(b + 24, 0x300).unwrap();
    can.observe_bits(3, CanLevel::Recessive, 129 * 11).unwrap();
    assert_eq!(can.pending(3), Ok(None));
    can.observe_bits(3, CanLevel::Recessive, 1).unwrap();
    let sent = can.arbitrate(3, None).unwrap().unwrap();
    assert_eq!(sent.id, 12);
    assert!(sent.fd && sent.brs);
    assert_eq!(&sent.data[60..], &[0x78, 0x56, 0x34, 0x12]);
    assert_eq!(can.read32(b + 0xd8), Ok(2));
    assert_eq!(can.pending(3).unwrap().unwrap().id, 200);
}

#[test]
fn subregions_fall_back_to_lower_priority_mpu_rules() {
    let mut s = SystemBlock::default();
    assert_eq!(s.read32(0xe000_ed90), Ok(0x1000));
    s.write32(0xe000_ed9c, 0x3000_0010).unwrap();
    s.write32(0xe000_eda0, 0x0302_001b).unwrap();
    s.write32(0xe000_ed9c, 0x3000_001f).unwrap();
    s.write32(0xe000_eda0, 0x1208_0217).unwrap();
    s.write32(0xe000_ed94, 5).unwrap();
    let a = 0x3000_0010;
    let region = s.mpu.region(a).unwrap();
    assert_eq!(region.number, 15);
    assert!(region.execute_never() && region.non_cacheable());
    assert!(s.mpu.allows(a, MpuAccess::Read, false));
    assert!(!s.mpu.allows(a, MpuAccess::Write, false));
    assert!(s.mpu.allows(a, MpuAccess::Write, true));
    assert!(!s.mpu.allows(a, MpuAccess::Execute, true));
    assert_eq!(s.mpu.region(a + 512).unwrap().number, 0);
    assert!(s.mpu.allows(a + 512, MpuAccess::Execute, false));
    assert!(!s.mpu.allows(0x4000_0000, MpuAccess::Read, false));
    assert_eq!(
        s.write32(0xe000_eda0, 0x0400_0017),
        Err(RegisterError::Configuration)
    );
    assert_eq!(s.read32(0xe000_eda0), Ok(0x1208_0217));
}

#[test]
fn core_faults_cache_operations_and_startup_settings_have_independent_effects() {
    let mut s = SystemBlock::default();
    for (addr, value) in [
        (0xe000_ed88, 0xf0_0000),
        (0xe000_ed24, 0x10000),
        (0x4000_8400, 0x2160),
        (0x4000_8404, 0x2022_bb7f),
        (0x5200_b400, 0x10001),
        (0x5200_b404, 0x0301_0111),
        (0x5200_b408, 0x0705_0333),
        (0x5200_2000, 0x24),
        (0x5c00_1004, 0x70_0007),
        (0x5c00_1054, 1 << 18),
    ] {
        s.write32(addr, value).unwrap();
        assert_eq!(s.read32(addr), Ok(value));
    }
    s.write32(0xe000_ed14, 0x30000).unwrap();
    assert_eq!(s.read32(0xe000_ed14), Ok(0x70200));
    s.write32(0xe000_ed84, 0).unwrap();
    assert_eq!(s.read32(0xe000_ed80), Ok(0xf01f_e019));
    s.write32(0xe000_ed84, 1).unwrap();
    assert_eq!(s.read32(0xe000_ed80), Ok(0xf03f_e009));
    for op in [
        0xe000_ef50,
        0xe000_ef5c,
        0xe000_ef60,
        0xe000_ef68,
        0xe000_ef6c,
        0xe000_ef70,
        0xe000_ef74,
    ] {
        assert_eq!(s.read32(op), Ok(0));
        s.write32(op, 0x4000_0020).unwrap();
        assert_eq!(s.scb.last_maintenance(), Some((op, 0x4000_0020)));
    }
    s.scb.memory_fault(0x2000_0000);
    s.scb.bus_fault(0x4800_0000);
    assert_eq!(s.read32(0xe000_ed34), Ok(0x2000_0000));
    assert_eq!(s.read32(0xe000_ed38), Ok(0x4800_0000));
    assert_eq!(s.read32(0xe000_ed28), Ok(0x8282));
    s.write32(0xe000_ed28, 0x82).unwrap();
    assert_eq!(s.read32(0xe000_ed28), Ok(0x8200));
    assert_eq!(s.read32(0xe000_ed2c), Ok(1 << 30));
    s.write32(0xe000_ed2c, 1 << 30).unwrap();
    assert_eq!(s.read32(0xe000_ed2c), Ok(0));
    assert_eq!(s.read32(0x4802_1808), Err(RegisterError::State));
    s.rng.seed(0);
    s.write32(0x4802_1800, 4).unwrap();
    assert_eq!(s.read32(0x4802_1808), Ok(1013904223));
    assert_ne!(s.read32(0x4802_1808), Ok(1013904223));
}

#[test]
fn a_write_during_de_release_waits_for_both_guards() {
    let mut serial = SerialBank::default();
    let base = 0x4000_4400;
    serial.write32(base + 12, 64).unwrap();
    serial.write32(base + 8, 1 << 14).unwrap();
    serial.write32(base, (3 << 21) | (5 << 16) | 9).unwrap();
    serial.write32(base + 40, 1).unwrap();
    serial.advance_samples(base, 165).unwrap();
    assert_eq!(serial.take_tx(base), Ok(Some(1)));
    serial.write32(base + 40, 2).unwrap();
    serial.advance_samples(base, 165).unwrap();
    assert_eq!(serial.take_tx(base), Ok(None));
    serial.advance_samples(base, 1).unwrap();
    assert_eq!(serial.take_tx(base), Ok(Some(2)));
}

#[test]
fn duplicate_routes_and_missing_usart_buffering_are_rejected_before_enabling() {
    let mut dma = DmaController::default();
    for (cr, mux) in [(0x4002_0010, 0x4002_0800), (0x4002_0410, 0x4002_0820)] {
        dma.write32(mux, 46).unwrap();
        dma.write32(cr + 4, 2).unwrap();
        dma.write32(cr + 8, 0x4000_4828).unwrap();
        dma.write32(cr + 12, 0x2000_0000).unwrap();
        assert_eq!(dma.write32(cr, 0x41), Err(RegisterError::Configuration));
        assert_eq!(dma.read32(cr), Ok(0));
    }
    dma.write32(0x4002_0010, 0x10_0045).unwrap();
    assert_eq!(
        dma.write32(0x4002_0410, 0x10_0045),
        Err(RegisterError::State)
    );
    assert_eq!(dma.read32(0x4002_0410), Ok(0));
    assert_eq!(
        dma.transmit(46, 0x4000_4828, 1, &mut Memory::default()),
        Ok(None)
    );
    assert_eq!(dma.read32(0x4002_0000), Ok(8));
    assert_eq!(dma.read32(0x4002_0014), Ok(2));
    dma.write32(0x4002_0410, 0x10_0045).unwrap();
    assert_eq!(dma.stream_for(46), Some(8));
}

#[test]
fn queue_put_index_cycles_past_pending_entries_before_reusing_a_low_slot() {
    let mut can = FdcanBank::default();
    let b = 0x4000_a000;
    can.write32(b + 24, 3).unwrap();
    can.write32(b + 0xc0, 0x4400_0000).unwrap();
    can.write32(b + 24, 0).unwrap();
    can.observe_bits(1, CanLevel::Recessive, 11).unwrap();
    can.write32(b + 0xd0, 3).unwrap();
    assert_eq!(can.read32(b + 0xc4), Ok(2 << 16));
    can.arbitrate(1, None).unwrap();
    assert_eq!(can.read32(b + 0xc4), Ok(2 << 16));
    can.write32(b + 0xd0, 4).unwrap();
    assert_eq!(can.read32(b + 0xc4), Ok(3 << 16));
    can.write32(b + 0xd0, 8).unwrap();
    assert_eq!(can.read32(b + 0xc4), Ok(0));
    assert_eq!(can.read32(b + 0xcc), Ok(14));
}

#[test]
fn dma_coherency_checks_tcm_d2_clock_dcache_invalidation_and_mpu_regions() {
    let mut s = SystemBlock::default();
    // ITCM and DTCM are unreachable by DMA1/DMA2.
    assert_eq!(
        s.check_dma_coherency(0x0000_0100, 16, true),
        Err(CacheHazard::TcmUnreachable)
    );
    assert_eq!(
        s.check_dma_coherency(0x2000_0000, 64, true),
        Err(CacheHazard::TcmUnreachable)
    );
    // D2 SRAM1 requires its AHB2 clock enabled.
    assert_eq!(
        s.check_dma_coherency(0x3000_0000, 32, false),
        Err(CacheHazard::UnclockedD2Sram)
    );
    // With D-cache disabled, AXI SRAM and clocked D2 SRAM1 are safe.
    assert_eq!(s.check_dma_coherency(0x2400_0000, 64, false), Ok(()));
    assert_eq!(s.check_dma_coherency(0x3000_0000, 32, true), Ok(()));

    // Enabling CCR.DC without invalidating all 256 sets x 4 ways flags UninvalidatedDcache.
    s.write32(0xe000_ed14, 1 << 16).unwrap();
    assert!(s.scb.dcache_enabled_without_invalidation());
    assert_eq!(
        s.check_dma_coherency(0x2400_0000, 64, true),
        Err(CacheHazard::UninvalidatedDcache)
    );

    // Proper startup: sweep all 256 sets x 4 ways of DCISW, then enable CCR.DC.
    let mut clean = SystemBlock::default();
    for way in 0..4u32 {
        for set in 0..256u32 {
            let op = if way % 2 == 0 {
                0xe000_ef60
            } else {
                0xe000_ef74
            };
            clean.write32(op, (way << 30) | (set << 5)).unwrap();
        }
    }
    assert!(clean.scb.dcache_fully_invalidated());
    clean.write32(0xe000_ed14, 1 << 16).unwrap();
    assert!(!clean.scb.dcache_enabled_without_invalidation());
    // Default memory map makes SRAM cacheable -> DMA hazard until marked Non-Cacheable in MPU.
    assert_eq!(
        clean.check_dma_coherency(0x3000_0000, 64, true),
        Err(CacheHazard::CacheableDmaRegion)
    );
    // Configure MPU region 0: 0x3000_0000, 32 KiB (SIZE=14 -> 0x1d), TEX=1 C=0 B=0 (Non-Cacheable).
    clean.write32(0xe000_ed9c, 0x3000_0010).unwrap();
    clean.write32(0xe000_eda0, 0x0308_001d).unwrap();
    clean.write32(0xe000_ed94, 5).unwrap(); // ENABLE | PRIVDEFENA
    assert_eq!(clean.check_dma_coherency(0x3000_0000, 64, true), Ok(()));
    assert_eq!(
        clean.check_dma_coherency(0x2400_0000, 64, true),
        Err(CacheHazard::CacheableDmaRegion)
    );
}

#[test]
fn rng_health_configuration_uses_a_one_access_key_while_conditioning_is_in_reset() {
    let mut s = SystemBlock::default();
    let (cr, sr, dr, htcr) = (0x4802_1800, 0x4802_1804, 0x4802_1808, 0x4802_1810);
    let key = 0x1759_0abc;
    assert_eq!(s.read32(htcr), Err(RegisterError::State));
    s.write32(htcr, key).unwrap();
    assert_eq!(s.read32(htcr), Ok(0x5a4e));
    assert_eq!(s.read32(htcr), Err(RegisterError::State));

    s.write32(htcr, key).unwrap();
    assert_eq!(s.write32(htcr, 0xaa74), Err(RegisterError::State));
    s.write32(cr, (1 << 30) | 12).unwrap();
    assert_eq!(s.read32(cr), Ok(0x4080_000c));
    assert_eq!(s.read32(sr), Ok(0));
    assert_eq!(s.read32(dr), Err(RegisterError::State));
    assert!(!s.rng.interrupt_pending());
    assert_eq!(s.write32(htcr, 0xaa74), Err(RegisterError::State));
    s.write32(htcr, key).unwrap();
    s.read32(cr).unwrap(); // An intervening RNG access consumes the key.
    assert_eq!(s.write32(htcr, 0xaa74), Err(RegisterError::State));
    s.write32(htcr, key).unwrap();
    s.write32(htcr, 0xaa74).unwrap();
    assert_eq!(s.write32(htcr, 0x1234), Err(RegisterError::State));

    s.write32(cr, 12).unwrap();
    assert_eq!(s.read32(sr), Ok(1));
    assert!(s.rng.interrupt_pending());
    s.write32(htcr, key).unwrap();
    assert_eq!(s.read32(htcr), Ok(0xaa74));
}
