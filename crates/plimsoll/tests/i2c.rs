//! RM0468 Rev 3 §§52.4, 52.7. ES0491 Rev 9 §2.18 line and timing faults excluded.
use plimsoll::stm32h723::{
    I2c, I2cTarget,
    RegisterError::{Access, Configuration, State},
};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Target {
    starts: Vec<(u8, bool)>,
    writes: Vec<u8>,
    stops: usize,
    reads: u8,
}

impl I2cTarget for Target {
    fn start(&mut self, address: u8, read: bool) -> bool {
        self.starts.push((address, read));
        address == 0x36
    }
    fn write(&mut self, byte: u8) -> bool {
        self.writes.push(byte);
        byte != 0xee
    }
    fn read(&mut self) -> u8 {
        self.reads += 1;
        self.reads
    }
    fn stop(&mut self) {
        self.stops += 1;
    }
}

#[test]
fn reload_keeps_the_bus_and_repeated_start_changes_direction_without_stop() {
    let mut bus = I2c::new(Target::default());
    assert_eq!(bus.read32(0x18), Ok(1));
    bus.write32(0x10, 0x1042_1a23).unwrap();
    bus.write32(0, 1).unwrap();
    bus.write32(4, 0x0301_206c).unwrap();
    assert_eq!(bus.read32(4), Ok(0x0301_006c));
    assert_eq!(bus.read32(0x18), Ok(0x8003));
    bus.write8(0x28, 9).unwrap();
    assert_eq!(bus.read32(0x18), Ok(0x8081));
    bus.write32(4, 0x0001_006c).unwrap();
    bus.write32(0x28, 10).unwrap();
    assert_eq!(bus.read32(0x18), Ok(0x8041));
    bus.write32(4, 0x0202_246c).unwrap();
    assert_eq!(bus.read32(0x18), Ok(0x8005));
    assert_eq!(bus.read8(0x24), Ok(1));
    assert_eq!(bus.target().stops, 0);
    assert_eq!(bus.read32(0x24), Ok(2));
    assert_eq!(bus.read32(0x18), Ok(0x21));
    assert_eq!(bus.target().starts, [(0x36, false), (0x36, true)]);
    assert_eq!(bus.target().writes, [9, 10]);
    assert_eq!(bus.target().stops, 1);
}

#[test]
fn address_and_data_nacks_stop_immediately_and_latch_independently() {
    let mut bus = I2c::new(Target::default());
    bus.write32(0, 0x11).unwrap();
    for address in 0..128 {
        bus.write32(4, 0x0002_2000 | address << 1).unwrap();
        assert_eq!(bus.target().starts.last(), Some(&(address as u8, false)));
        if address == 0x36 {
            bus.write8(0x28, 0xee).unwrap();
        }
        assert_eq!(bus.read32(0x18), Ok(0x31));
        assert!(bus.interrupt_pending());
        assert_eq!(bus.write8(0x28, 42), Err(State));
        bus.write32(0x1c, 16).unwrap();
        assert!(!bus.interrupt_pending());
        assert_eq!(bus.read32(0x18), Ok(0x21));
        bus.write32(0x1c, 32).unwrap();
        assert_eq!(bus.read32(0x18), Ok(1));
    }
    assert_eq!(bus.target().stops, 128);
    assert_eq!(bus.target().writes, [0xee]);
}

#[test]
fn zero_bytes_and_the_maximum_reload_count_are_distinct() {
    let mut bus = I2c::new(Target::default());
    bus.write32(0, 1).unwrap();
    bus.write32(4, 0x0200_206c).unwrap();
    assert_eq!(bus.read32(0x18), Ok(0x21));
    bus.write32(0x1c, 32).unwrap();
    bus.write32(4, 0x01ff_246c).unwrap();
    for byte in 1..=255 {
        assert_eq!(bus.read8(0x24), Ok(byte));
    }
    assert_eq!(bus.read32(0x18), Ok(0x8081));
    assert_eq!(bus.write32(4, 0x46c), Err(State));
    assert_eq!(bus.write32(4, 0x1006c), Err(State));
    bus.write32(4, 0x4000).unwrap();
    assert_eq!(bus.read32(0x18), Ok(0x21));
    assert_eq!(bus.target().stops, 2);
}

#[test]
fn rejected_requests_leave_the_controller_and_target_unchanged() {
    let mut bus = I2c::new(Target::default());
    assert_eq!(bus.write32(4, 0x206c), Err(State));
    assert_eq!(bus.write32(0x10, 0x0100_0000), Err(Configuration));
    bus.write32(0, 1).unwrap();
    bus.write32(4, 0x0001_206c).unwrap();
    let before = bus.clone();
    for (reg, value, error) in [
        (0, 1 << 16, Configuration),
        (0, 1 << 20, Configuration),
        (4, 0x286c, Configuration),
        (4, 0x606c, Configuration),
        (4, 0x206c, State),
        (0x28, 256, Configuration),
        (0x10, 0, State),
        (8, 1, Access),
        (0x1c, 1, Configuration),
    ] {
        assert_eq!(bus.write32(reg, value), Err(error));
        assert_eq!(bus, before);
    }
    assert_eq!(bus.read8(0x24), Err(State));
    assert_eq!(bus.read32(0x28), Err(Access));
    assert_eq!(bus, before);
}

#[test]
fn disabling_drops_a_pending_read_without_inventing_a_stop_or_target_byte() {
    let mut bus = I2c::new(Target::default());
    bus.write32(0, 5).unwrap();
    bus.write32(4, 0x0201_246c).unwrap();
    assert!(bus.interrupt_pending());
    bus.write32(0, 0).unwrap();
    assert_eq!(bus.read32(0x18), Ok(1));
    assert!(!bus.interrupt_pending());
    assert_eq!(bus.read8(0x24), Err(State));
    assert_eq!(bus.target().reads, 0);
    assert_eq!(bus.target().stops, 0);
}

#[test]
fn bus_errors_arbitration_loss_busy_line_and_clock_stretch_follow_i2c_v2() {
    let mut bus = I2c::new(Target::default());
    bus.write32(0, 0x81).unwrap(); // PE | ERRIE
    // Wedged SDA (bus busy) makes START fail with ARLO without invoking target.
    bus.set_bus_busy(true);
    assert_ne!(bus.read32(0x18).unwrap() & (1 << 15), 0); // BUSY
    bus.write32(4, 0x0201_206c).unwrap();
    assert_ne!(bus.read32(0x18).unwrap() & (1 << 9), 0); // ARLO
    assert!(bus.interrupt_pending());
    assert!(bus.target().starts.is_empty());
    bus.write32(0x1c, 1 << 9).unwrap();
    assert!(!bus.interrupt_pending());
    bus.set_bus_busy(false);

    // Clock stretching withholds TXIS until released.
    bus.set_clock_stretch(true);
    bus.write32(4, 0x0201_206c).unwrap();
    assert_eq!(bus.read32(0x18).unwrap() & 2, 0); // TXIS withheld
    assert_eq!(bus.write8(0x28, 1), Err(State));
    bus.set_clock_stretch(false);
    assert_ne!(bus.read32(0x18).unwrap() & 2, 0); // TXIS visible

    // Bus error aborts active transfer, raises BERR and ERRIE interrupt.
    bus.inject_bus_error();
    assert_ne!(bus.read32(0x18).unwrap() & (1 << 8), 0); // BERR
    assert_eq!(bus.read32(0x18).unwrap() & (1 << 15), 0); // BUSY cleared
    assert!(bus.interrupt_pending());
    assert_eq!(bus.target().stops, 1);
    bus.write32(0x1c, 1 << 8).unwrap();
    assert!(!bus.interrupt_pending());

    // Mid-transfer arbitration loss also aborts and raises ARLO.
    bus.write32(4, 0x0201_206c).unwrap();
    bus.inject_arbitration_lost();
    assert_ne!(bus.read32(0x18).unwrap() & (1 << 9), 0);
    assert!(bus.interrupt_pending());
    assert_eq!(bus.target().stops, 2);
}
