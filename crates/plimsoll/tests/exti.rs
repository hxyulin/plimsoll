//! RM0468 Rev 3 §§12.4.2–5, 20.5–6 and Tables 140 and 144.

use plimsoll::stm32h723::{Exti, RegisterError};

#[test]
fn masked_edges_are_lost_but_masking_does_not_acknowledge_a_pending_request() {
    let mut x = Exti::default();
    for offset in [0, 4, 8, 0x88, 0x408, 0x40c, 0x410, 0x414] {
        assert_eq!(x.read32(offset), Ok(0));
    }
    assert_eq!(x.read32(0x80), Ok(0xffc0_0000));
    x.write32(0, 1).unwrap();
    x.set_pin_level(0, 0, true).unwrap();
    x.write32(0x80, 1).unwrap();
    x.set_pin_level(0, 0, true).unwrap();
    x.set_pin_level(0, 0, false).unwrap();
    assert_eq!(x.read32(0x88), Ok(0));
    x.set_pin_level(0, 0, true).unwrap();
    x.write32(0x80, 0).unwrap();
    assert_eq!(x.pending_irqs().next(), None);
    assert_eq!(x.read32(0x88), Ok(1));
    x.write32(0x80, 1).unwrap();
    assert_eq!(x.pending_irqs().next(), Some(6));
    x.write32(0x88, 1).unwrap();
    assert_eq!(x.read32(0x88), Ok(0));
}

#[test]
fn each_line_routes_the_selected_ports_falling_edge_to_the_correct_vector() {
    for (pin, irq) in [6, 7, 8, 9, 10, 23, 23, 23, 23, 23, 40, 40, 40, 40, 40, 40]
        .into_iter()
        .enumerate()
    {
        let pin = pin as u8;
        let mut x = Exti::default();
        x.write32(0x408 + 4 * u32::from(pin / 4), 2 << (4 * (pin % 4)))
            .unwrap();
        x.write32(4, 0xffff).unwrap();
        x.write32(0x80, 0xffff).unwrap();
        x.set_pin_level(0, pin, true).unwrap();
        x.set_pin_level(0, pin, false).unwrap();
        x.set_pin_level(2, pin, true).unwrap();
        assert_eq!(x.read32(0x88), Ok(0));
        x.set_pin_level(2, pin, false).unwrap();
        assert_eq!(x.read32(0x88), Ok(1 << pin));
        assert!(x.pending_irqs().eq([irq]));
    }
}

#[test]
fn software_triggers_self_clear_and_shared_irqs_survive_partial_acknowledgement() {
    let mut x = Exti::default();
    x.write32(0x80, 0xffff).unwrap();
    // Without RTSR1 or FTSR1 enabled, SWIER1 does not latch CPUPR1 (RM0468 §20.5.5).
    x.write32(8, 0xffff).unwrap();
    assert_eq!(x.read32(0x88), Ok(0));
    x.write32(0, 0x00ff).unwrap();
    x.write32(4, 0xff00).unwrap();
    x.write32(0x80, 0xfffe).unwrap();
    x.write32(8, 0xffff).unwrap();
    assert_eq!(x.read32(8), Ok(0));
    assert_eq!(x.read32(0x88), Ok(0xfffe));
    assert!(x.pending_irqs().eq([7, 8, 9, 10, 23, 40]));
    x.write32(0x88, 0x7ddf).unwrap();
    assert!(x.pending_irqs().eq([23, 40]));
    x.write32(0x88, 0x220).unwrap();
    assert!(x.pending_irqs().eq([40]));
}

#[test]
fn bad_ports_pins_routes_and_widths_leave_the_entire_controller_unchanged() {
    let mut x = Exti::default();
    let saved = x;
    for (offset, value) in [
        (0, 65536),
        (8, 65536),
        (0x82, 1),
        (0x88, 65536),
        (0x408, 0x8012),
        (0x40c, 0x90),
        (0x414, 0xf),
        (0x418, 0),
    ] {
        assert!(x.write32(offset, value).is_err());
        assert_eq!(x, saved);
    }
    for (port, pin) in [(8, 0), (0, 16), (255, 255), (10, 4)] {
        assert!(x.set_pin_level(port, pin, true).is_err());
        assert_eq!(x, saved);
    }
}

#[test]
fn compensation_readiness_follows_csi_and_software_enable() {
    let mut x = Exti::default();
    assert_eq!(x.read32(0x748), Ok(0));
    assert_eq!(x.write32(0x748, 1), Err(RegisterError::Access));
    assert_eq!(x.read32(0x420), Ok(0));

    x.write32(0x420, 0x1_0103).unwrap();
    assert_eq!(x.read32(0x420), Ok(0x1_0003));
    x.set_csi_running(true);
    assert_eq!(x.read32(0x420), Ok(0x1_0103));
    assert_eq!(x.write32(0x420, 4), Err(RegisterError::Configuration));
    x.set_csi_running(false);
    assert_eq!(x.read32(0x420), Ok(0x1_0003));
    x.set_csi_running(true);
    x.reset_syscfg();
    assert_eq!(x.read32(0x420), Ok(0));
    x.write32(0x420, 1).unwrap();
    assert_eq!(x.read32(0x420), Ok(0x101));
}
