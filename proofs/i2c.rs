//! RM0468 Rev 3 §§52.4.16, 52.6 and 52.7. Master commands and discrete bus faults.
//! Busy START raising ARLO and target callbacks on abort are model assumptions.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723;
use stm32h723::{I2c, I2cTarget, RegisterError};

const START: u32 = 1 << 13;
const STOP: u32 = 1 << 14;
const ERRIE: u32 = 1 << 7;
const TXIS: u32 = 2;
const RXNE: u32 = 4;
const BERR: u32 = 1 << 8;
const ARLO: u32 = 1 << 9;
const BUSY: u32 = 1 << 15;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct Target {
    ack: bool,
    started: Option<(u8, bool)>,
    bytes: u8,
    stops: u8,
}

impl I2cTarget for Target {
    fn start(&mut self, address: u8, read: bool) -> bool {
        assert!(self.started.replace((address, read)).is_none());
        self.ack
    }

    fn write(&mut self, _: u8) -> bool {
        self.bytes += 1;
        true
    }

    fn read(&mut self) -> u8 {
        self.bytes += 1;
        0x5a
    }

    fn stop(&mut self) {
        self.stops += 1;
    }
}

#[kani::proof]
fn bus_busy_and_fault_injections_enforce_arlo_berr_and_clock_stretch() {
    let address: u8 = kani::any();
    kani::assume(address < 128);
    let ack: bool = kani::any();
    let bus_busy: bool = kani::any();
    let stretched: bool = kani::any();
    let read: bool = kani::any();
    let target = Target {
        ack,
        ..Target::default()
    };
    let mut bus = I2c::new(target);
    bus.write32(0, 1 | ERRIE).unwrap();
    bus.set_bus_busy(bus_busy);
    bus.set_clock_stretch(stretched);
    // Two bytes leave an active transfer after the first service.
    let command = START | 2 << 16 | u32::from(read) << 10 | u32::from(address) << 1;
    bus.write32(4, command).unwrap();
    if bus_busy {
        assert_eq!(*bus.target(), target);
        assert_eq!(bus.read32(0x18).unwrap(), BUSY | ARLO | 1);
        assert!(bus.interrupt_pending());
        bus.write32(0x1c, ARLO).unwrap();
        assert_eq!(bus.read32(0x18).unwrap(), BUSY | 1);
        assert!(!bus.interrupt_pending());
        return;
    }

    assert_eq!(bus.target().started, Some((address, read)));
    assert!(!bus.interrupt_pending());
    if !ack {
        assert_eq!(bus.target().stops, 1);
        assert_eq!(bus.read32(0x18).unwrap(), 0x31); // STOPF, NACKF, TXE
        return;
    }

    let ready = if read { RXNE } else { TXIS };
    if stretched {
        assert_eq!(bus.read32(0x18).unwrap(), BUSY | 1);
        let held = bus.clone();
        assert_eq!(bus.write8(0x28, 0xa5), Err(RegisterError::State));
        assert_eq!(bus.read8(0x24), Err(RegisterError::State));
        assert_eq!(bus, held);
        bus.set_clock_stretch(false);
    }
    assert_eq!(bus.read32(0x18).unwrap(), BUSY | ready | 1);
    if read {
        assert_eq!(bus.read8(0x24), Ok(0x5a));
    } else {
        bus.write8(0x28, 0xa5).unwrap();
    }
    assert_eq!(bus.target().bytes, 1);
    assert_eq!(bus.target().stops, 0);
    assert_eq!(bus.read32(0x18).unwrap(), BUSY | ready | 1);

    let fault = if kani::any::<bool>() {
        bus.inject_bus_error();
        BERR
    } else {
        bus.inject_arbitration_lost();
        ARLO
    };
    assert_eq!(bus.target().stops, 1);
    assert_eq!(bus.read32(0x18).unwrap(), fault | 1);
    assert!(bus.interrupt_pending());
    bus.write32(0, 1).unwrap();
    assert!(!bus.interrupt_pending());
    bus.write32(0, 1 | ERRIE).unwrap();
    assert!(bus.interrupt_pending());
    bus.write32(0x1c, fault).unwrap();
    assert_eq!(bus.read32(0x18).unwrap(), 1);
    assert!(!bus.interrupt_pending());
}

#[kani::proof]
fn rejected_cr2_commands_preserve_controller_and_target_state() {
    let mut bus = I2c::new(Target {
        ack: true,
        ..Target::default()
    });
    bus.write32(0, 1).unwrap();
    let start: bool = kani::any();
    if start && kani::any::<bool>() {
        bus.write32(4, START | 1 << 16).unwrap();
    }
    let before = bus.clone();
    let fields = kani::any::<u32>() & 0x03ff_04fe;
    let command = fields | STOP | if start { START } else { 0 };
    let error = if start {
        RegisterError::Configuration
    } else {
        RegisterError::State
    };
    assert_eq!(bus.write32(4, command), Err(error));
    assert_eq!(bus, before);
}
