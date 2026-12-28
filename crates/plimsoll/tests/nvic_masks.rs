//! PM0253 Rev 6 §§2.3.7, 2.4.5–7, 4.2.9 and 4.3.3–8. Arm DDI 0403E.e §B1.5.4.

use Exception::{External, PendSv, SysTick};
use plimsoll::stm32h723::{Exception, Nvic, RegisterError};

const DMA: Exception = External(11);
const TIMER: Exception = External(28);
const ISER: u32 = 0xe000_e100;
const ICSR: u32 = 0xe000_ed04;
const AIRCR: u32 = 0xe000_ed0c;
const SHPR1: u32 = 0xe000_ed18;
const SHPR2: u32 = 0xe000_ed1c;
const SHPR3: u32 = 0xe000_ed20;
const DMA_PRIORITY: u32 = 0xe000_e40b;
const RETTOBASE: u32 = 1 << 11;
const ISRPENDING: u32 = 1 << 22;
const PENDSTSET: u32 = 1 << 26;
const PENDSVSET: u32 = 1 << 28;

fn write_word(nvic: &mut Nvic, addr: u32, word: u32) {
    nvic.write(addr, &word.to_le_bytes()).unwrap();
}

fn read_word(nvic: &Nvic, addr: u32) -> u32 {
    let mut bytes = [0; 4];
    nvic.read(addr, &mut bytes).unwrap();
    u32::from_le_bytes(bytes)
}

#[test]
fn basepri_masks_equal_and_lower_priorities_at_the_implemented_resolution() {
    for (priority, allowed) in [(0x50, true), (0x60, false), (0x70, false)] {
        let mut nvic = Nvic::default();
        nvic.write(SHPR3 + 3, &[priority]).unwrap();
        nvic.pend(SysTick).unwrap();

        for basepri in [0, 0x0f] {
            assert_eq!(nvic.effective_priority(false, false, basepri), 256);
            assert_eq!(nvic.select_masked(false, false, basepri), Some(SysTick));
        }
        for basepri in [0x60, 0x6f] {
            assert_eq!(nvic.effective_priority(false, false, basepri), 0x60);
            assert_eq!(nvic.can_preempt(SysTick, false, false, basepri), allowed);
            assert_eq!(
                nvic.select_masked(false, false, basepri),
                allowed.then_some(SysTick)
            );
        }

        let pending = nvic.clone();
        let result = nvic.accept_masked(SysTick, false, false, 0x60);
        if allowed {
            assert_eq!(result, Ok(()));
            assert_eq!(nvic.active(), Some(SysTick));
            assert_eq!(read_word(&nvic, ICSR), RETTOBASE | 15);
        } else {
            assert_eq!(result, Err(RegisterError::State));
            assert_eq!(nvic, pending);
        }
    }
}

#[test]
fn faultmask_and_primask_block_even_priority_zero_without_consuming_it() {
    let mut nvic = Nvic::default();
    nvic.pend(PendSv).unwrap();
    let pending = nvic.clone();
    for (primask, faultmask, expected) in [(true, false, 0), (false, true, -1), (true, true, -1)] {
        assert_eq!(nvic.effective_priority(primask, faultmask, 0x10), expected);
        assert!(!nvic.can_preempt(PendSv, primask, faultmask, 0x10));
        assert_eq!(nvic.select_masked(primask, faultmask, 0x10), None);
        assert_eq!(
            nvic.accept_masked(PendSv, primask, faultmask, 0x10),
            Err(RegisterError::State)
        );
        assert_eq!(nvic, pending);
    }
    assert_eq!(nvic.select_masked(false, false, 0x10), Some(PendSv));
    assert!(!nvic.can_preempt(External(42), false, false, 0));
    assert!(!nvic.can_preempt(External(u16::MAX), false, false, 0));
}

#[test]
fn every_group_uses_subpriority_for_arbitration_and_group_priority_for_preemption() {
    for (group, active_priority) in [0x90, 0x90, 0x90, 0x90, 0x80, 0x80, 0x80, 0]
        .into_iter()
        .enumerate()
    {
        let mut nvic = Nvic::default();
        write_word(&mut nvic, AIRCR, 0x05fa_0000 | (group as u32) << 8);
        write_word(&mut nvic, ISER, 1 << 11);
        nvic.write(SHPR3 + 2, &[0x90, 0x80]).unwrap();
        nvic.write(DMA_PRIORITY, &[0x90]).unwrap();
        nvic.pend(DMA).unwrap();
        nvic.pend(PendSv).unwrap();
        nvic.pend(SysTick).unwrap();
        assert_eq!(nvic.select_masked(false, false, 0x90), Some(SysTick));
        assert_eq!(nvic.effective_priority(false, false, 0x90), 0x90);

        write_word(&mut nvic, ICSR, 1 << 25);
        assert_eq!(nvic.select_masked(false, false, 0), Some(PendSv));
        nvic.accept_masked(PendSv, false, false, 0).unwrap();
        nvic.pend(SysTick).unwrap();
        assert_eq!(nvic.effective_priority(false, false, 0), active_priority);
        assert_eq!(
            nvic.select_masked(false, false, 0x90),
            (group < 4).then_some(SysTick)
        );

        nvic.write(DMA_PRIORITY, &[0]).unwrap();
        assert_eq!(nvic.can_preempt(DMA, false, false, 0x10), group != 7);
        assert_eq!(
            nvic.select_masked(false, false, 0x10),
            (group != 7).then_some(DMA)
        );
        nvic.complete(PendSv).unwrap();
        assert_eq!(nvic.select_masked(false, false, 0x10), Some(DMA));
    }
}

#[test]
fn reprioritizing_the_current_handler_preserves_the_outer_handlers_priority() {
    let mut nvic = Nvic::default();
    write_word(&mut nvic, ISER, 1 << 11);
    nvic.write(SHPR3 + 2, &[0x40, 0x10]).unwrap();
    nvic.write(DMA_PRIORITY, &[0x50]).unwrap();
    nvic.pend(PendSv).unwrap();
    nvic.accept(PendSv, false).unwrap();
    nvic.pend(SysTick).unwrap();
    nvic.accept(SysTick, false).unwrap();
    nvic.write(SHPR3 + 3, &[0xf0]).unwrap();
    nvic.pend(DMA).unwrap();
    assert_eq!(nvic.effective_priority(false, false, 0), 0x40);
    assert_eq!(nvic.effective_priority(false, false, 0x30), 0x30);
    assert_eq!(nvic.select_masked(false, false, 0x60), None);
}

#[test]
fn returning_from_a_nested_handler_chains_to_a_waiter_that_can_preempt_the_outer_handler() {
    let mut nvic = Nvic::default();
    write_word(&mut nvic, ISER, (1 << 11) | (1 << 28));
    nvic.write(SHPR3 + 2, &[0xa0, 0x10]).unwrap();
    nvic.write(DMA_PRIORITY, &[0x60]).unwrap();
    nvic.write(0xe000_e41c, &[0xa0]).unwrap();
    nvic.pend(PendSv).unwrap();
    nvic.accept(PendSv, false).unwrap();
    nvic.pend(SysTick).unwrap();
    nvic.accept(SysTick, false).unwrap();
    nvic.pend(DMA).unwrap();
    nvic.pend(TIMER).unwrap();

    let nested = nvic.clone();
    assert_eq!(
        nvic.tail_chain(PendSv, false, false, 0),
        Err(RegisterError::State)
    );
    assert_eq!(nvic, nested);
    assert_eq!(nvic.select(false), None);
    assert_eq!(nvic.tail_chain(SysTick, false, false, 0x70), Ok(Some(DMA)));
    assert_eq!(nvic.active(), Some(DMA));
    assert_eq!(nvic.active_depth(), 2);
    assert_eq!(nvic.tail_chain(DMA, false, false, 0), Ok(None));
    assert_eq!(nvic.active(), Some(PendSv));
    assert_eq!(nvic.active_depth(), 1);
    assert_eq!(nvic.tail_chain(PendSv, false, false, 0), Ok(Some(TIMER)));
    assert_eq!(nvic.active_depth(), 1);
}

#[test]
fn returning_to_a_held_line_resamples_it_and_applies_the_return_masks() {
    let mut nvic = Nvic::default();
    write_word(&mut nvic, ISER, 1 << 11);
    nvic.write(DMA_PRIORITY, &[0x40]).unwrap();
    nvic.set_level(11, true).unwrap();
    nvic.accept(DMA, false).unwrap();
    assert_eq!(read_word(&nvic, ICSR), RETTOBASE | 27);
    assert_eq!(nvic.tail_chain(DMA, false, false, 0x50), Ok(Some(DMA)));
    assert_eq!(nvic.active_depth(), 1);
    assert_eq!(read_word(&nvic, ICSR), RETTOBASE | 27);

    for (primask, faultmask, basepri) in [(true, false, 0), (false, true, 0), (false, false, 0x40)]
    {
        assert_eq!(nvic.tail_chain(DMA, primask, faultmask, basepri), Ok(None));
        assert_eq!(nvic.active_depth(), 0);
        assert_eq!(read_word(&nvic, ICSR), ISRPENDING | (27 << 12) | RETTOBASE);
        nvic.accept(DMA, false).unwrap();
    }
    nvic.set_level(11, false).unwrap();
    assert_eq!(nvic.tail_chain(DMA, false, false, 0), Ok(None));
    assert_eq!(read_word(&nvic, ICSR), RETTOBASE);
}

#[test]
fn system_priorities_accept_aligned_transfers_and_reject_nonzero_reserved_lanes() {
    let mut nvic = Nvic::default();
    for (addr, bytes, expected) in [
        (SHPR1, [0x1f, 0x2e, 0x3d, 0], [0x10, 0x20, 0x30, 0]),
        (SHPR2, [0, 0, 0, 0x4c], [0, 0, 0, 0x40]),
        (SHPR3, [0, 0, 0x5b, 0x6a], [0, 0, 0x50, 0x60]),
    ] {
        assert_eq!(read_word(&nvic, addr), 0);
        nvic.write(addr, &bytes).unwrap();
        assert_eq!(read_word(&nvic, addr).to_le_bytes(), expected);
        for lane in [0, 2] {
            let mut halfword = [0; 2];
            nvic.read(addr + lane, &mut halfword).unwrap();
            assert_eq!(halfword, expected[lane as usize..lane as usize + 2]);
        }
        for (lane, byte) in expected.into_iter().enumerate() {
            let mut actual = [0xff];
            nvic.read(addr + lane as u32, &mut actual).unwrap();
            assert_eq!(actual, [byte]);
        }
    }

    nvic.write(SHPR1, &[0x7f, 0x8f]).unwrap();
    nvic.write(SHPR1 + 2, &[0x9f]).unwrap();
    nvic.write(SHPR2 + 2, &[0, 0xaf]).unwrap();
    nvic.write(SHPR2 + 3, &[0xbf]).unwrap();
    nvic.write(SHPR3 + 2, &[0xcf, 0xdf]).unwrap();
    nvic.write(SHPR3 + 3, &[0xef]).unwrap();
    assert_eq!(read_word(&nvic, SHPR1), 0x0090_8070);
    assert_eq!(read_word(&nvic, SHPR2), 0xb000_0000);
    assert_eq!(read_word(&nvic, SHPR3), 0xe0c0_0000);

    let written = nvic.clone();
    for (addr, bytes) in [
        (SHPR1 + 3, &[1][..]),
        (SHPR1 + 2, &[0x10, 1]),
        (SHPR2, &[1, 0, 0, 0x20]),
        (SHPR2 + 1, &[1]),
        (SHPR2 + 2, &[1, 0x20]),
        (SHPR3, &[0, 1, 0x30, 0x40]),
    ] {
        assert_eq!(nvic.write(addr, bytes), Err(RegisterError::Configuration));
        assert_eq!(nvic, written);
    }
    for addr in [SHPR1, SHPR2, SHPR3] {
        let mut halfword = [0x55; 2];
        assert_eq!(
            nvic.read(addr + 1, &mut halfword),
            Err(RegisterError::Access)
        );
        assert_eq!(halfword, [0x55; 2]);
        assert_eq!(nvic.write(addr + 1, &[0; 2]), Err(RegisterError::Access));
        assert_eq!(nvic.write(addr + 2, &[0; 4]), Err(RegisterError::Access));
        assert_eq!(nvic, written);
    }
}

#[test]
fn icsr_reports_pending_and_active_status_independently_across_nested_returns() {
    let mut nvic = Nvic::default();
    assert_eq!(read_word(&nvic, ICSR), RETTOBASE);
    nvic.pend(TIMER).unwrap();
    assert_eq!(read_word(&nvic, ICSR), ISRPENDING | RETTOBASE);
    write_word(&mut nvic, ISER, 1 << 11);
    nvic.write(DMA_PRIORITY, &[0x40]).unwrap();
    nvic.write(SHPR3 + 2, &[0x70, 0x10]).unwrap();
    nvic.pend(DMA).unwrap();
    nvic.accept(DMA, false).unwrap();
    write_word(&mut nvic, ICSR, PENDSVSET | PENDSTSET);
    assert_eq!(
        read_word(&nvic, ICSR),
        PENDSVSET | PENDSTSET | ISRPENDING | (15 << 12) | RETTOBASE | 27
    );
    nvic.accept(SysTick, false).unwrap();
    assert_eq!(nvic.select(true), None);
    assert_eq!(nvic.select(false), None);
    let nested = PENDSVSET | ISRPENDING | (14 << 12) | 15;
    assert_eq!(read_word(&nvic, ICSR), nested);
    for (faultmask, basepri, pending) in [(false, 0x80, 14), (false, 0x7f, 0), (true, 0, 0)] {
        let mut bytes = [0; 4];
        nvic.read_masked(ICSR, &mut bytes, faultmask, basepri)
            .unwrap();
        assert_eq!(
            u32::from_le_bytes(bytes),
            PENDSVSET | ISRPENDING | (pending << 12) | 15
        );
    }

    nvic.complete(SysTick).unwrap();
    let outer = PENDSVSET | ISRPENDING | (14 << 12) | RETTOBASE | 27;
    assert_eq!(read_word(&nvic, ICSR), outer);
    write_word(&mut nvic, ICSR, outer);
    write_word(&mut nvic, ICSR, 1 << 27);
    assert_eq!(read_word(&nvic, ICSR), ISRPENDING | RETTOBASE | 27);
    nvic.complete(DMA).unwrap();
    write_word(&mut nvic, 0xe000_e280, 1 << 28);
    assert_eq!(read_word(&nvic, ICSR), RETTOBASE);
}
