//! RM0468 Rev 3 §§11.3, 11.3.4–5 and 11.4.6–7, pp. 512 and 520–521.
//! Use manual offsets and a per-pin truth table independent of the device implementation.

use plimsoll::stm32h723::GpioOutput;

fn latch(port: &GpioOutput) -> u16 {
    let mut bytes = [0; 2];
    port.read(0x14, &mut bytes).unwrap();
    u16::from_le_bytes(bytes)
}

#[test]
fn reset_clears_the_latch_and_set_reset_reads_as_zero_even_after_a_write() {
    let mut port = GpioOutput::default();
    assert_eq!(latch(&port), 0);
    port.write(0x18, &[0x21, 0x80, 0, 0]).unwrap();
    let mut data = [0xff; 4];
    port.read(0x18, &mut data).unwrap();
    assert_eq!(data, [0; 4]);
    assert_eq!(latch(&port), 0x8021);
}

#[test]
fn every_pin_obeys_the_set_priority_truth_table_without_changing_its_neighbours() {
    // Columns are the initial bit, low-half request, high-half request, and result.
    let cases = [
        (0, 0, 0, 0),
        (0, 0, 1, 0),
        (0, 1, 0, 1),
        (0, 1, 1, 1),
        (1, 0, 0, 1),
        (1, 0, 1, 0),
        (1, 1, 0, 1),
        (1, 1, 1, 1),
    ];
    let mut port = GpioOutput::default();
    for bit in 0..16 {
        for (old, set, clear, result) in cases {
            let other = 0xa55a_u16 & !(1 << bit);
            let initial = other | (old << bit);
            port.write(0x14, &initial.to_le_bytes()).unwrap();
            let request: u32 = (set << bit) | (clear << (bit + 16));
            port.write(0x18, &request.to_le_bytes()).unwrap();
            assert_eq!(
                latch(&port),
                other | (result << bit),
                "pin {bit}, request {request:#x}"
            );
        }
    }
}

#[test]
fn a_mixed_request_updates_all_selected_pins_for_every_initial_latch_value() {
    let mut port = GpioOutput::default();
    for initial in 0..=u16::MAX {
        port.write(0x14, &u32::from(initial).to_le_bytes()).unwrap();
        // Set pins 0 and 15, clear 1 and 14. Request both operations on pin 8.
        port.write(0x18, &0x4102_8101_u32.to_le_bytes()).unwrap();
        assert_eq!(
            latch(&port),
            (initial & 0x3efc) | 0x8101,
            "initial {initial:#06x}"
        );
    }
}

#[test]
fn subword_writes_address_only_the_selected_little_endian_lanes() {
    let mut port = GpioOutput::default();
    port.write(0x14, &[0x12, 0x34]).unwrap();
    port.write(0x15, &[0x80]).unwrap();
    assert_eq!(latch(&port), 0x8012);
    port.write(0x18, &[0x80]).unwrap();
    port.write(0x19, &[0x01]).unwrap();
    assert_eq!(latch(&port), 0x8192);
    port.write(0x1a, &[0x02]).unwrap();
    port.write(0x1b, &[0x80]).unwrap();
    assert_eq!(latch(&port), 0x0190);
    port.write(0x18, &[0x40, 0x80]).unwrap();
    port.write(0x1a, &[0x80, 0x01]).unwrap();
    let mut byte = [0];
    port.read(0x15, &mut byte).unwrap();
    assert_eq!(byte, [0x80]);
    assert_eq!(latch(&port), 0x8050);
}

#[test]
fn unsupported_bus_requests_leave_the_latch_and_read_destination_unchanged() {
    // This is the simulator's diagnostic policy, independent of Cortex-M fault handling.
    let mut port = GpioOutput::default();
    port.write(0x14, &[0x34, 0x12]).unwrap();
    for (offset, len) in [
        (0x10, 4),
        (0x14, 0),
        (0x14, 3),
        (0x14, 8),
        (0x15, 2),
        (0x1a, 4),
        (u32::MAX, 4),
    ] {
        let mut data = [0x55; 8];
        assert!(port.write(offset, &data[..len]).is_err());
        assert!(port.read(offset, &mut data[..len]).is_err());
        assert_eq!(data, [0x55; 8]);
        assert_eq!(latch(&port), 0x1234);
    }
    assert!(port.write(0x14, &[0, 0, 1, 0]).is_err());
    assert_eq!(latch(&port), 0x1234);
}
