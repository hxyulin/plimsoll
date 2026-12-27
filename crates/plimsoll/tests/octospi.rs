//! RM0468 Rev 3 §§25.4.8, 25.7.1–10, 14–17. ES0491 Rev 9 §2.8, SDR without DQS.
use plimsoll::stm32h723::{
    OctoSpi, OctoSpiPhase,
    RegisterError::{Access, Configuration, State},
};

#[test]
fn a_quad_read_counts_each_phase_and_holds_busy_until_the_fifo_drains() {
    let mut bus = OctoSpi::default();
    bus.write32(8, 0x0016_0000).unwrap();
    bus.write32(12, 2).unwrap();
    bus.write32(0, 1).unwrap();
    bus.write32(0x40, 1).unwrap();
    bus.write32(0x100, 0x0303_2301).unwrap();
    bus.write32(0x110, 0xeb).unwrap();
    bus.write32(0x120, 0xff).unwrap();
    bus.write32(0x108, 4).unwrap();
    bus.write32(0x48, 0x7ffffe).unwrap();
    assert!(bus.pending().is_none());
    bus.write32(0, 0x1000_0301).unwrap();
    let before = bus.clone();
    assert_eq!(bus.write32(0x48, 0x7fffff), Err(Configuration));
    assert_eq!(bus, before);
    bus.write32(0x48, 0x7ffffe).unwrap();
    let command = bus.pending().unwrap();
    assert_eq!(
        command.instruction,
        Some(OctoSpiPhase {
            value: 0xeb,
            bytes: 1,
            lines: 1
        })
    );
    assert_eq!(
        command.address,
        Some(OctoSpiPhase {
            value: 0x7ffffe,
            bytes: 3,
            lines: 4
        })
    );
    assert_eq!(
        command.alt_bytes,
        Some(OctoSpiPhase {
            value: 255,
            bytes: 1,
            lines: 4
        })
    );
    assert_eq!(
        (command.dummy_cycles, command.data_lines, command.data_len),
        (4, 4, 2)
    );
    let before = bus.clone();
    assert_eq!(bus.supply_read(&[1]), Err(Configuration));
    assert_eq!(bus, before);
    bus.supply_read(&[0x31, 0x32]).unwrap();
    // 8 + 6 + 2 + 4 + 2 serial periods through the first byte, divider 3.
    bus.advance_kernel_clocks(65);
    assert_eq!(bus.read8(0x50), Err(State));
    bus.advance_kernel_clocks(1);
    assert_eq!(bus.read32(0x20), Ok(0x120));
    bus.advance_kernel_clocks(6);
    assert_eq!(bus.read32(0x20), Ok(0x226));
    assert_eq!(bus.read8(0x50), Ok(0x31));
    let before = bus.clone();
    for reg in [0, 0x40, 0x48, 0x110] {
        assert_eq!(bus.write32(reg, 0), Err(State));
    }
    assert_eq!(bus, before);
    assert_eq!(bus.read8(0x50), Ok(0x32));
    assert_eq!(bus.read32(0x20), Ok(2));
    bus.write32(0x24, 2).unwrap();
    assert_eq!(bus.read32(0x20), Ok(0));
}

#[test]
fn a_full_read_fifo_pauses_the_wire_without_banking_idle_clocks() {
    let mut bus = OctoSpi::default();
    bus.write32(0, 0x1000_1f01).unwrap();
    bus.write32(0x40, 32).unwrap();
    bus.write32(0x100, 0x0100_0001).unwrap();
    bus.write32(0x110, 0x81).unwrap();
    bus.supply_read(&(0..33).collect::<Vec<_>>()).unwrap();
    bus.advance_kernel_clocks(u32::MAX);
    assert_eq!(bus.read32(0x20), Ok(0x2024));
    assert_eq!(bus.read8(0x50), Ok(0));
    bus.advance_kernel_clocks(7);
    assert_eq!(bus.read32(0x20), Ok(0x1f20));
    bus.advance_kernel_clocks(1);
    assert_eq!(bus.read32(0x20), Ok(0x2026));
    for b in 1..33 {
        assert_eq!(bus.read8(0x50), Ok(b));
    }
    assert_eq!(bus.read32(0x20), Ok(2));
}

#[test]
fn write_data_reaches_the_peer_only_on_complete_serial_bytes() {
    let mut bus = OctoSpi::default();
    bus.write32(0, 1).unwrap();
    bus.write32(0x100, 0x0100_0013).unwrap();
    bus.write32(0x40, 32).unwrap();
    bus.write32(0x110, 0x1234).unwrap();
    for b in 0..32 {
        bus.write8(0x50, b).unwrap();
    }
    assert_eq!(bus.read32(0x20), Ok(0x2020));
    assert_eq!(bus.write8(0x50, 32), Err(State));
    bus.advance_kernel_clocks(11);
    assert!(bus.pending().unwrap().write_data.is_empty());
    bus.advance_kernel_clocks(1);
    assert_eq!(bus.pending().unwrap().write_data, [0]);
    bus.write8(0x50, 32).unwrap();
    bus.advance_kernel_clocks(255);
    assert!(bus.take_completed().is_none());
    bus.advance_kernel_clocks(1);
    let tx = bus.take_completed().unwrap();
    assert_eq!(
        tx.instruction,
        Some(OctoSpiPhase {
            value: 0x1234,
            bytes: 2,
            lines: 4
        })
    );
    assert_eq!(tx.write_data, (0..33).collect::<Vec<_>>());
    assert_eq!(bus.read32(0x20).unwrap() & 0x22, 2);
}

#[test]
fn command_only_mode_uses_the_full_prescaler_and_rejects_invalid_triggers() {
    let mut bus = OctoSpi::default();
    bus.write32(0x100, 1).unwrap();
    bus.write32(12, 255).unwrap();
    let before = bus.clone();
    for (reg, value, error) in [
        (0x110, 6, State),
        (0, 0x2000_0001, Configuration),
        (0x100, 2, Configuration),
        (0x100, 9, Configuration),
        (0x40, u32::MAX, Configuration),
        (0x24, 4, Configuration),
        (0x108, 32, Configuration),
        (0x50, 1, Access),
    ] {
        assert_eq!(bus.write32(reg, value), Err(error));
        assert_eq!(bus, before);
    }
    bus.write32(0, 1).unwrap();
    bus.write32(0x110, 6).unwrap();
    bus.advance_kernel_clocks(2047);
    assert!(bus.take_completed().is_none());
    bus.advance_kernel_clocks(1);
    assert_eq!(bus.take_completed().unwrap().data_len, 0);
}

#[test]
fn split_commands_are_rejected_before_a_data_write_can_start_the_bus() {
    let mut bus = OctoSpi::default();
    bus.write32(0, 0x0002_0001).unwrap();
    bus.write32(8, 0x001f_0000).unwrap();
    bus.write32(0x10, 0x0004_0000).unwrap();
    bus.write32(0x14, 24).unwrap();
    bus.write32(0x40, 1).unwrap();
    bus.write32(0x100, 0x0300_0101).unwrap();
    bus.write32(0x110, 0x25).unwrap();
    bus.write32(0x48, 15).unwrap();
    let before = bus.clone();
    assert_eq!(bus.write8(0x50, 0x76), Err(Configuration));
    assert_eq!(bus, before);
    bus.write32(0x48, 14).unwrap();
    bus.write8(0x50, 0x76).unwrap();
    bus.advance_kernel_clocks(u32::MAX);
    assert!(!bus.interrupt_pending());
    bus.write8(0x50, 0x77).unwrap();
    bus.advance_kernel_clocks(1);
    assert!(!bus.interrupt_pending());
    bus.advance_kernel_clocks(1);
    assert!(bus.interrupt_pending());
    assert_eq!(bus.take_completed().unwrap().write_data, [0x76, 0x77]);
    bus.write32(0x24, 2).unwrap();
    assert!(!bus.interrupt_pending());
    bus.write32(0x14, 18).unwrap();
    assert_eq!(bus.write8(0x50, 1), Err(Configuration));
}
