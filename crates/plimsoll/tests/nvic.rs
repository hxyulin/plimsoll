//! RM0468 Rev 3 Table 140, DS13313 Rev 5 Table 1, PM0253 Rev 6 §§2.4, 4.2, 4.3.

use Exception::{External, PendSv, SysTick};
use plimsoll::stm32h723::{Exception, Nvic, RegisterError};

const DMA: Exception = External(11);
const TIMER: Exception = External(28);

fn write(nvic: &mut Nvic, addr: u32, word: u32) {
    nvic.write(addr, &word.to_le_bytes()).unwrap();
}

fn read(nvic: &Nvic, addr: u32) -> u32 {
    let mut bytes = [0; 4];
    nvic.read(addr, &mut bytes).unwrap();
    u32::from_le_bytes(bytes)
}

#[test]
fn a_disabled_irq_stays_pending_through_masking_and_failed_entry() {
    let mut n = Nvic::default();
    assert_eq!(DMA.number(), 27);
    assert_eq!(read(&n, 0xe000_ed04), 1 << 11);
    write(&mut n, 0xe000_ef00, 11); // STIR
    assert_eq!(read(&n, 0xe000_ed04), (1 << 22) | (1 << 11));
    assert_eq!(read(&n, 0xe000_e280), 1 << 11);
    assert_eq!(n.select(false), None);
    write(&mut n, 0xe000_e100, 1 << 11);
    assert_eq!(read(&n, 0xe000_e180), 1 << 11);
    assert_eq!(read(&n, 0xe000_ed04), (1 << 22) | (27 << 12) | (1 << 11));
    let pending = n.clone();
    assert_eq!(n.select(true), None);
    assert_eq!(n.accept(DMA, true), Err(RegisterError::State));
    assert_eq!(n.select(false), Some(DMA));
    assert_eq!(n.accept(TIMER, false), Err(RegisterError::State));
    assert_eq!(n, pending);
    n.accept(DMA, false).unwrap();
    assert_eq!(read(&n, 0xe000_e300), 1 << 11);
    assert_eq!(read(&n, 0xe000_ed04), (1 << 11) | 27);
    write(&mut n, 0xe000_e180, 1 << 11);
    write(&mut n, 0xe000_e200, 1 << 11);
    n.complete(DMA).unwrap();
    assert_eq!(n.active(), None);
    assert_eq!(read(&n, 0xe000_e300), 0);
    assert_eq!(read(&n, 0xe000_e200), 1 << 11);
    assert_eq!(n.select(false), None);
    write(&mut n, 0xe000_e100, 1 << 11);
    assert_eq!(n.select(false), Some(DMA));
}

#[test]
fn a_held_line_repends_on_return_and_rising_edges_latch_even_while_active() {
    let mut n = Nvic::default();
    write(&mut n, 0xe000_e100, 1 << 11);
    n.set_level(11, true).unwrap();
    write(&mut n, 0xe000_e280, 1 << 11);
    n.accept(DMA, false).unwrap();
    n.set_level(11, true).unwrap();
    assert_eq!(read(&n, 0xe000_e200), 0);
    n.complete(DMA).unwrap();
    n.accept(DMA, false).unwrap();
    n.set_level(11, false).unwrap();
    n.set_level(11, true).unwrap();
    n.set_level(11, false).unwrap();
    assert_eq!(read(&n, 0xe000_e200), 1 << 11);
    assert_eq!(n.select(false), None);
    n.complete(DMA).unwrap();
    n.accept(DMA, false).unwrap();
    n.pend(DMA).unwrap();
    write(&mut n, 0xe000_e280, 1 << 11);
    assert_eq!(n.active(), Some(DMA));
    n.complete(DMA).unwrap();
    assert_eq!(n.select(false), None);
}

#[test]
fn systick_and_pendsv_share_priority_order_and_can_be_cleared_independently() {
    let mut n = Nvic::default();
    write(&mut n, 0xe000_ed04, (1 << 28) | (1 << 26));
    assert_eq!(n.select(false), Some(PendSv)); // Lower exception number wins ties.
    assert_eq!(read(&n, 0xe000_ed04), 0x1400_e800);
    n.write(0xe000_ed22, &[0xfe, 0x27]).unwrap();
    assert_eq!(read(&n, 0xe000_ed20), 0x20f0_0000);
    assert_eq!(n.select(false), Some(SysTick));
    write(&mut n, 0xe000_ed04, 1 << 25);
    assert_eq!(n.select(false), Some(PendSv));
    n.pend(SysTick).unwrap();
    write(&mut n, 0xe000_ed04, 1 << 27);
    assert_eq!(n.select(false), Some(SysTick));
    n.accept(SysTick, false).unwrap();
    n.pend(SysTick).unwrap();
    n.pend(SysTick).unwrap();
    assert_eq!(n.select(false), None);
    assert_eq!(read(&n, 0xe000_ed04), 0x0400_f80f);
    n.complete(SysTick).unwrap();
    n.accept(SysTick, false).unwrap();
    n.complete(SysTick).unwrap();
    assert_eq!(n.select(false), None);
}

#[test]
fn nested_handlers_return_in_reverse_order_and_retain_active_bits() {
    let mut n = Nvic::default();
    write(&mut n, 0xe000_e100, (1 << 11) | (1 << 28));
    n.write(0xe000_e40b, &[0x5f]).unwrap();
    write(&mut n, 0xe000_e41c, 0x8765_438f);
    assert_eq!(read(&n, 0xe000_e41c), 0x8060_4080);
    n.pend(TIMER).unwrap();
    n.accept(TIMER, false).unwrap();
    n.pend(DMA).unwrap();
    n.accept(DMA, false).unwrap();
    assert_eq!(read(&n, 0xe000_e300), (1 << 11) | (1 << 28));
    assert_eq!(read(&n, 0xe000_ed04), 27);
    n.pend(SysTick).unwrap();
    n.accept(SysTick, false).unwrap();
    assert_eq!(read(&n, 0xe000_ed04), 15);
    assert_eq!(n.complete(DMA), Err(RegisterError::State));
    assert_eq!(n.active(), Some(SysTick));
    n.complete(SysTick).unwrap();
    n.complete(DMA).unwrap();
    assert_eq!(read(&n, 0xe000_ed04), (1 << 11) | 44);
    n.complete(TIMER).unwrap();
    assert_eq!(n.complete(TIMER), Err(RegisterError::State));
}

#[test]
fn every_priority_pair_obeys_the_binary_point_and_vector_tiebreak() {
    // PM0253 Rev 6 Table 56 restricted to the four implemented high bits.
    for (group, subpriorities) in [1, 1, 1, 1, 2, 4, 8, 16].into_iter().enumerate() {
        for dma in 0u8..16 {
            for tick in 0u8..16 {
                let mut n = Nvic::default();
                write(&mut n, 0xe000_ed0c, 0x05fa_0000 | (group as u32) << 8);
                assert_eq!(read(&n, 0xe000_ed0c), 0xfa05_0000 | (group as u32) << 8);
                write(&mut n, 0xe000_e100, 1 << 11);
                n.write(0xe000_e40b, &[dma << 4]).unwrap();
                n.write(0xe000_ed23, &[tick << 4]).unwrap();
                n.pend(DMA).unwrap();
                n.pend(SysTick).unwrap();
                let first = if dma < tick { DMA } else { SysTick };
                assert_eq!(n.select(false), Some(first));
                write(&mut n, 0xe000_ed04, 1 << 25);
                n.accept(DMA, false).unwrap();
                n.pend(SysTick).unwrap();
                let preempts = tick / subpriorities < dma / subpriorities;
                assert_eq!(n.select(false), preempts.then_some(SysTick));
                assert_eq!(n.select(true), None);
                n.complete(DMA).unwrap();
                assert_eq!(n.select(false), Some(SysTick));
            }
        }
    }
}

#[test]
fn all_wired_lines_round_trip_and_disconnected_vectors_are_rejected() {
    // Unwired positions from RM0468 Table 140 and H723-specific omissions in DS13313 Table 1.
    let holes = [
        42, 64, 65, 66, 67, 79, 91, 98, 99, 100, 101, 103, 104, 105, 106, 107, 108, 109, 114, 121,
        123, 126, 143, 148, 151, 152,
    ];
    let mut count = 0;
    for irq in 0..240u16 {
        let mut n = Nvic::default();
        let source = External(irq);
        if holes.contains(&irq) || irq >= 163 {
            assert_eq!(n.pend(source), Err(RegisterError::Configuration));
            assert_eq!(n.set_level(irq, true), Err(RegisterError::Configuration));
            assert_eq!(n, Nvic::default());
            continue;
        }
        let offset = u32::from(irq / 32) * 4;
        let bit = 1 << (irq % 32);
        write(&mut n, 0xe000_e100 + offset, bit);
        write(&mut n, 0xe000_e200 + offset, bit);
        assert_eq!(n.select(false), Some(source));
        n.accept(source, false).unwrap();
        assert_eq!(read(&n, 0xe000_e300 + offset), bit);
        assert_eq!(read(&n, 0xe000_ed04) & 0x1ff, u32::from(irq) + 16);
        n.complete(source).unwrap();
        count += 1;
    }
    assert_eq!(count, 137);
}

#[test]
fn unsupported_accesses_and_unpredictable_commands_leave_state_intact() {
    let mut n = Nvic::default();
    write(&mut n, 0xe000_ed0c, 0x1234_0700); // Wrong AIRCR key is ignored.
    assert_eq!(read(&n, 0xe000_ed0c), 0xfa05_0000);
    for (addr, value) in [
        (0xe000_e104, 0x401u32), // Also sets reserved IRQ 42.
        (0xe000_e428, 0x0010_0010),
        (0xe000_ed04, 0x1c00_0000),
        (0xe000_ed04, 0x1600_0000),
        (0xe000_ed0c, 0x05fa_0004),
        (0xe000_ef00, 0x0001_0000),
    ] {
        assert_eq!(
            n.write(addr, &value.to_le_bytes()),
            Err(RegisterError::Configuration)
        );
    }
    for (addr, len) in [
        (0xe000_e180, 1),
        (0xe000_e401, 2),
        (0xe000_e300, 4),
        (0xe000_e118, 4),
        (0xe000_e400, 0),
        (u32::MAX, 4),
    ] {
        assert_eq!(n.write(addr, &[0; 4][..len]), Err(RegisterError::Access));
    }
    let mut bytes = [0x55; 4];
    assert_eq!(n.read(0xe000_ef00, &mut bytes), Err(RegisterError::Access));
    assert_eq!(bytes, [0x55; 4]);
    assert_eq!(
        n.pend(External(u16::MAX)),
        Err(RegisterError::Configuration)
    );
    assert_eq!(n, Nvic::default());
}

#[test]
fn clearing_the_dma_source_before_return_prevents_a_second_service() {
    let mut n = Nvic::default();
    write(&mut n, 0xe000_e100, 1 << 11);
    n.set_level(11, true).unwrap();
    n.accept(DMA, false).unwrap();
    n.set_level(11, true).unwrap();
    n.set_level(11, false).unwrap();
    n.complete(DMA).unwrap();
    assert_eq!(read(&n, 0xe000_e200), 0);
    assert_eq!(n.select(false), None);

    // A pulse already latched before entry survives the source going low.
    n.set_level(11, true).unwrap();
    n.set_level(11, false).unwrap();
    assert_eq!(n.select(false), Some(DMA));
}

#[test]
fn pending_sources_arbitrate_across_banks_after_dynamic_reprioritization() {
    let mut n = Nvic::default();
    write(&mut n, 0xe000_e100, 1 << 11);
    write(&mut n, 0xe000_e114, 1 << 2);
    n.pend(External(162)).unwrap();
    n.pend(DMA).unwrap();
    assert_eq!(n.select(false), Some(DMA));
    n.write(0xe000_e40b, &[0x6a]).unwrap();
    n.write(0xe000_e4a2, &[0x2f]).unwrap();
    let mut last = [0];
    n.read(0xe000_e4a2, &mut last).unwrap();
    assert_eq!(last, [0x20]);
    assert_eq!(n.select(false), Some(External(162)));
    n.accept(External(162), false).unwrap();
    assert_eq!(n.select(false), None);
    n.write(0xe000_e40b, &[0x11]).unwrap();
    assert_eq!(n.select(false), Some(DMA));
}
