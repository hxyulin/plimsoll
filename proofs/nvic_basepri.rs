//! PM0253 Rev 6 §2.3.7 and Table 56. Arm DDI 0403E.e §B1.5.4 defines active grouping.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Exception, Nvic, RegisterError};

#[kani::proof]
#[kani::unwind(7)]
fn masks_and_active_groups_constrain_selection_and_execution_priority() {
    let grouping: u8 = kani::any();
    kani::assume(grouping < 8);
    let dma: u8 = kani::any();
    let tick: u8 = kani::any();
    let basepri: u8 = kani::any();
    let primask: bool = kani::any();
    let faultmask: bool = kani::any();

    let mut nvic = Nvic::default();
    let irq = Exception::External(11);
    let candidate = Exception::SysTick;
    nvic.write(0xe000_ed0c, &[0, grouping, 0xfa, 5]).unwrap();
    nvic.write(0xe000_e100, &[0, 8, 0, 0]).unwrap();
    nvic.write(0xe000_e40b, &[dma]).unwrap();
    nvic.write(0xe000_ed23, &[tick]).unwrap();
    nvic.pend(irq).unwrap();
    nvic.accept(irq, false).unwrap();
    nvic.pend(candidate).unwrap();

    let group_mask = [0xf0, 0xf0, 0xf0, 0xf0, 0xe0, 0xc0, 0x80, 0][usize::from(grouping)];
    let threshold = basepri / 16;
    let unmasked = !faultmask && !primask && (threshold == 0 || tick / 16 < threshold);
    let mask_priority = if faultmask {
        -1
    } else if primask {
        0
    } else if threshold != 0 {
        i16::from(threshold) * 16
    } else {
        256
    };
    let preempts = unmasked && (tick & group_mask) < (dma & group_mask);
    assert_eq!(
        nvic.effective_priority(primask, faultmask, basepri),
        mask_priority.min(i16::from(dma & group_mask))
    );
    assert_eq!(
        nvic.can_preempt(candidate, primask, faultmask, basepri),
        preempts
    );
    assert_eq!(
        nvic.select_masked(primask, faultmask, basepri),
        preempts.then_some(candidate)
    );

    nvic.complete(irq).unwrap();
    assert_eq!(
        nvic.effective_priority(primask, faultmask, basepri),
        mask_priority
    );
    assert_eq!(
        nvic.select_masked(primask, faultmask, basepri),
        unmasked.then_some(candidate)
    );
}

fn read_u32(nvic: &Nvic, addr: u32, faultmask: bool, basepri: u8) -> u32 {
    let mut bytes = [0; 4];
    nvic.read_masked(addr, &mut bytes, faultmask, basepri)
        .unwrap();
    u32::from_le_bytes(bytes)
}

fn group_mask(grouping: u8) -> u8 {
    [0xf0, 0xf0, 0xf0, 0xf0, 0xe0, 0xc0, 0x80, 0][usize::from(grouping)]
}

#[kani::proof]
#[kani::unwind(7)]
fn nested_preemption_and_lifo_complete_preserve_active_stack_across_prigroup() {
    // Non-trivial PRIGROUP = 5 splits 4 implemented priority bits into 2 group + 2 subpriority.
    let grouping: u8 = 5;
    let p0: u8 = kani::any();
    let p1: u8 = kani::any();
    let p1_reprio: u8 = kani::any();
    let mask = group_mask(grouping);
    kani::assume((p1 & mask) < (p0 & mask));

    let e0 = Exception::PendSv;
    let e1 = Exception::External(11);

    let mut nvic = Nvic::default();
    nvic.write(0xe000_ed0c, &[0, grouping, 0xfa, 5]).unwrap();
    nvic.write(0xe000_e100, &(1_u32 << 11).to_le_bytes())
        .unwrap();
    nvic.write(0xe000_ed22, &[p0]).unwrap();
    nvic.write(0xe000_e40b, &[p1]).unwrap();

    // Completing in Thread mode fails atomically.
    assert_eq!(nvic.complete(e0), Err(RegisterError::State));
    assert_eq!(nvic.active(), None);
    assert_eq!(nvic.active_depth(), 0);

    nvic.pend(e0).unwrap();
    nvic.accept(e0, false).unwrap();
    assert_eq!(nvic.active(), Some(e0));
    assert_eq!(nvic.active_depth(), 1);

    nvic.pend(e1).unwrap();
    assert!(nvic.can_preempt(e1, false, false, 0));
    nvic.accept(e1, false).unwrap();
    assert_eq!(nvic.active(), Some(e1));
    assert_eq!(nvic.active_depth(), 2);

    // Out-of-order completion of outer handler fails atomically.
    assert_eq!(nvic.complete(e0), Err(RegisterError::State));
    assert_eq!(nvic.active(), Some(e1));
    assert_eq!(nvic.active_depth(), 2);

    // Reprioritizing the inner handler still honors all active group priorities.
    nvic.write(0xe000_e40b, &[p1_reprio]).unwrap();
    let min_active = i16::from((p0 & mask).min(p1_reprio & mask));
    assert_eq!(nvic.effective_priority(false, false, 0), min_active);

    // Strict LIFO unwind restores the preempted outer handler cleanly.
    nvic.complete(e1).unwrap();
    assert_eq!(nvic.active(), Some(e0));
    assert_eq!(nvic.active_depth(), 1);

    nvic.complete(e0).unwrap();
    assert_eq!(nvic.active(), None);
    assert_eq!(nvic.active_depth(), 0);
}

#[kani::proof]
#[kani::unwind(7)]
fn tail_chain_is_atomic_and_respects_outer_priority_and_return_masks() {
    let grouping: u8 = 5;
    let p_outer: u8 = 0x80;
    let p_inner: u8 = 0x40;
    let p_waiter: u8 = kani::any::<u8>() & 0xf0;
    let primask: bool = kani::any();
    let faultmask: bool = kani::any();
    let basepri: u8 = kani::any::<u8>() & 0xf0;

    let mask = group_mask(grouping);
    let outer = Exception::PendSv;
    let inner = Exception::SysTick;
    let waiter = Exception::External(11);

    let mut nvic = Nvic::default();
    nvic.write(0xe000_ed0c, &[0, grouping, 0xfa, 5]).unwrap();
    nvic.write(0xe000_e100, &(1_u32 << 11).to_le_bytes())
        .unwrap();
    nvic.write(0xe000_ed22, &[p_outer, p_inner]).unwrap();
    nvic.write(0xe000_e40b, &[p_waiter]).unwrap();

    nvic.pend(outer).unwrap();
    nvic.accept(outer, false).unwrap();
    nvic.pend(inner).unwrap();
    nvic.accept(inner, false).unwrap();
    nvic.pend(waiter).unwrap();

    assert_eq!(
        nvic.tail_chain(outer, false, false, 0),
        Err(RegisterError::State)
    );
    assert_eq!(nvic.active(), Some(inner));
    assert_eq!(nvic.active_depth(), 2);

    let threshold = basepri / 16;
    let unmasked = !faultmask && !primask && (threshold == 0 || p_waiter / 16 < threshold);
    let chains = unmasked && (p_waiter & mask) < (p_outer & mask);
    assert_eq!(
        nvic.tail_chain(inner, primask, faultmask, basepri),
        Ok(chains.then_some(waiter))
    );
    if chains {
        assert_eq!(nvic.active(), Some(waiter));
        assert_eq!(nvic.active_depth(), 2);
    } else {
        assert_eq!(nvic.active(), Some(outer));
        assert_eq!(nvic.active_depth(), 1);
    }
}

#[kani::proof]
#[kani::unwind(8)]
fn outermost_tail_chain_resamples_held_level_under_return_masks() {
    let p_waiter: u8 = kani::any();
    let primask: bool = kani::any();
    let faultmask: bool = kani::any();
    let basepri: u8 = kani::any();
    let held: bool = kani::any();

    let waiter = Exception::External(11);
    let mut nvic = Nvic::default();
    nvic.write(0xe000_e100, &(1_u32 << 11).to_le_bytes())
        .unwrap();
    nvic.write(0xe000_e40b, &[p_waiter]).unwrap();
    nvic.set_level(11, true).unwrap();
    nvic.accept(waiter, false).unwrap();
    nvic.set_level(11, held).unwrap();

    let threshold = basepri / 16;
    let unmasked = !faultmask && !primask && (threshold == 0 || p_waiter / 16 < threshold);
    let reenters = held && unmasked;
    assert_eq!(
        nvic.tail_chain(waiter, primask, faultmask, basepri),
        Ok(reenters.then_some(waiter))
    );
    assert_eq!(nvic.active(), reenters.then_some(waiter));
    assert_eq!(nvic.active_depth(), usize::from(reenters));
    assert_eq!(
        read_u32(&nvic, 0xe000_e200, false, 0) != 0,
        held && !reenters
    );
}

#[kani::proof]
#[kani::unwind(8)]
fn icsr_vectactive_vectpending_and_rettobase_agree_with_active_and_pending_state() {
    let depth: u8 = kani::any();
    kani::assume(depth <= 2);
    let p_pendsv: u8 = kani::any();
    let p_systick: u8 = kani::any();
    let p_irq12: u8 = kani::any();
    let p_irq13: u8 = kani::any();
    let pend_pendsv: bool = kani::any();
    let pend_systick: bool = kani::any();
    let pend_irq12: bool = kani::any();
    let pend_irq13: bool = kani::any();
    let en_irq12: bool = kani::any();
    let en_irq13: bool = kani::any();
    let faultmask: bool = kani::any();
    let basepri: u8 = kani::any();

    let outer = Exception::External(28);
    let inner = Exception::External(11);
    let irq12 = Exception::External(12);
    let irq13 = Exception::External(13);

    let mut nvic = Nvic::default();
    let iser =
        (1_u32 << 28) | (1_u32 << 11) | (u32::from(en_irq12) << 12) | (u32::from(en_irq13) << 13);
    nvic.write(0xe000_e100, &iser.to_le_bytes()).unwrap();
    nvic.write(0xe000_e41c, &[0xf0]).unwrap();
    nvic.write(0xe000_e40b, &[0x80]).unwrap();
    nvic.write(0xe000_e40c, &[p_irq12, p_irq13]).unwrap();
    nvic.write(0xe000_ed22, &[p_pendsv, p_systick]).unwrap();

    if depth >= 1 {
        nvic.pend(outer).unwrap();
        nvic.accept(outer, false).unwrap();
    }
    if depth >= 2 {
        nvic.pend(inner).unwrap();
        nvic.accept(inner, false).unwrap();
    }
    if pend_pendsv {
        nvic.pend(Exception::PendSv).unwrap();
    }
    if pend_systick {
        nvic.pend(Exception::SysTick).unwrap();
    }
    if pend_irq12 {
        nvic.pend(irq12).unwrap();
    }
    if pend_irq13 {
        nvic.pend(irq13).unwrap();
    }

    let icsr = read_u32(&nvic, 0xe000_ed04, faultmask, basepri);

    // VECTACTIVE agrees with active().
    let expected_active = nvic.active().map_or(0, Exception::number);
    assert_eq!(icsr & 0x1ff, u32::from(expected_active));

    // RETTOBASE is set in Thread mode (depth 0) and outermost handler (depth 1).
    assert_eq!(icsr & (1 << 11) != 0, depth < 2);

    // ISRPENDING reflects any pending external IRQ regardless of enable mask.
    assert_eq!(icsr & (1 << 22) != 0, pend_irq12 || pend_irq13);
    assert_eq!(icsr & (1 << 28) != 0, pend_pendsv);
    assert_eq!(icsr & (1 << 26) != 0, pend_systick);

    // VECTPENDING ranks pending enabled sources by (implemented priority, vector number),
    // applies FAULTMASK/BASEPRI, and ignores active priority (PM0253 Table 53).
    let threshold = if faultmask {
        -1_i16
    } else if basepri & 0xf0 != 0 {
        i16::from(basepri & 0xf0)
    } else {
        256
    };
    let candidates = [
        (pend_pendsv, p_pendsv & 0xf0, Exception::PendSv.number()),
        (pend_systick, p_systick & 0xf0, Exception::SysTick.number()),
        (pend_irq12 && en_irq12, p_irq12 & 0xf0, irq12.number()),
        (pend_irq13 && en_irq13, p_irq13 & 0xf0, irq13.number()),
    ];
    let mut best: Option<(u8, u16)> = None;
    for (eligible, prio, num) in candidates {
        if eligible && i16::from(prio) < threshold && best.is_none_or(|b| (prio, num) < b) {
            best = Some((prio, num));
        }
    }
    let expected_pending = best.map_or(0, |(_, num)| num);
    assert_eq!((icsr >> 12) & 0x1ff, u32::from(expected_pending));
}
