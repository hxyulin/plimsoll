//! PM0253 Rev 6 §2.3.7 and Table 56. Arm DDI 0403E.e §B1.5.4 defines active grouping.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Exception, Nvic};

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
