//! RM0468 Rev 3 Table 7, Table 118, §§15.3.4, 15.3.9–10, 15.3.14–16,
//! 15.3.19–20, 15.4–5, 17.3.2, 17.4.4, 17.6.1 and 53.8.12.

use plimsoll::stm32h723::{Dma1Stream0, RegisterError};

fn word(dma: &Dma1Stream0, address: u32) -> u32 {
    let mut bytes = [0; 4];
    dma.read(address, &mut bytes).unwrap();
    u32::from_le_bytes(bytes)
}

fn set(dma: &mut Dma1Stream0, address: u32, value: u32) {
    dma.write(address, &value.to_le_bytes()).unwrap();
}

fn configured(count: u16) -> Dma1Stream0 {
    let mut dma = Dma1Stream0::default();
    set(&mut dma, 0x4002_0018, 0x4000_4824);
    set(&mut dma, 0x4002_001c, 0x3000_0000);
    set(&mut dma, 0x4002_0014, u32::from(count));
    set(&mut dma, 0x4002_0800, 45);
    dma
}

#[test]
fn usart3_bytes_reach_sram_and_flags_stay_set_until_acknowledged() {
    let mut dma = configured(4);
    set(&mut dma, 0x4002_0010, 0x0010_041d);
    let mut memory = [0xcc; 5];
    for (index, byte) in [0x15, 0x39, 0xb0, 0x01].into_iter().enumerate() {
        assert!(dma.usart3_rx(byte, |address, data| {
            assert_eq!(address, 0x3000_0000 + index as u32);
            memory[index] = data;
            true
        }));
        assert_eq!(word(&dma, 0x4002_0014), 3 - index as u32);
        assert_eq!(word(&dma, 0x4002_001c), 0x3000_0000);
        assert_eq!(word(&dma, 0x4002_0000), [0, 0x10, 0x10, 0x30][index]);
        assert_eq!(dma.irq_asserted(), index >= 1);
    }
    assert_eq!(memory, [0x15, 0x39, 0xb0, 1, 0xcc]);
    assert_eq!(word(&dma, 0x4002_0010), 0x0010_041c);
    assert!(!dma.usart3_rx(4, |_, _| unreachable!()));
    set(&mut dma, 0x4002_0008, 0x10);
    assert_eq!(word(&dma, 0x4002_0000), 0x20);
    assert!(dma.irq_asserted());
    set(&mut dma, 0x4002_0008, 0x20);
    assert!(!dma.irq_asserted());

    // Re-enable without rewriting the count. RM0468 §15.5.6 reloads the programmed value.
    set(&mut dma, 0x4002_0010, 0x0010_041d);
    assert_eq!(word(&dma, 0x4002_0014), 4);
    assert!(dma.usart3_rx(5, |address, _| {
        assert_eq!(address, 0x3000_0000);
        true
    }));
}

#[test]
fn only_a_selected_request_with_a_nonzero_count_can_read_the_peripheral() {
    let mut dma = configured(0);
    set(&mut dma, 0x4002_0010, 0x0010_041d);
    assert!(!dma.usart3_rx(1, |_, _| unreachable!()));
    assert_eq!(word(&dma, 0x4002_0000), 0);
    let mut dma = configured(4);
    assert!(!dma.usart3_rx(1, |_, _| unreachable!()));
    dma.write(0x4002_0800, &[0]).unwrap();
    set(&mut dma, 0x4002_0010, 0x0010_041d);
    assert!(!dma.usart3_rx(1, |_, _| unreachable!()));
    assert_eq!(word(&dma, 0x4002_0014), 4);
    dma.write(0x4002_0800, &[45, 0]).unwrap();
    dma.write(0x4002_0802, &[0, 0]).unwrap();
    let mut byte = [0xff];
    dma.read(0x4002_0801, &mut byte).unwrap();
    assert_eq!(byte, [0]);
    assert_eq!(word(&dma, 0x4002_0800), 45);
    assert!(dma.usart3_rx(2, |_, _| true));
    assert_eq!(word(&dma, 0x4002_0014), 3);
}

#[test]
fn circular_reloads_reuse_the_base_and_set_flags_independently_of_interrupt_enables() {
    for n in (2_u16..=64).step_by(2) {
        for enables in [0, 8, 16, 24] {
            let mut dma = configured(n);
            set(&mut dma, 0x4002_0010, 0x0010_0501 | enables);
            for beat in 0..3 * n {
                let index = beat % n;
                assert!(dma.usart3_rx(0, |address, _| {
                    assert_eq!(address, 0x3000_0000 + u32::from(index));
                    true
                }));
                let half = index + 1 == n / 2;
                let complete = index + 1 == n;
                let expected = if half {
                    0x10
                } else if complete {
                    0x20
                } else {
                    0
                };
                assert_eq!(word(&dma, 0x4002_0000), expected);
                assert_eq!(
                    dma.irq_asserted(),
                    half && enables & 8 != 0 || complete && enables & 16 != 0
                );
                assert_eq!(word(&dma, 0x4002_0014), u32::from(n - ((index + 1) % n)));
                assert_eq!(word(&dma, 0x4002_0010) & 1, 1);
                set(&mut dma, 0x4002_0008, expected);
                assert!(!dma.irq_asserted());
            }
        }
    }
}

#[test]
fn failed_destination_writes_stop_the_stream_and_a_new_block_can_recover() {
    let mut dma = configured(2);
    set(&mut dma, 0x4002_0010, 0x0010_0505);
    assert!(dma.usart3_rx(1, |_, _| true));
    assert!(!dma.irq_asserted());
    assert!(dma.usart3_rx(2, |address, _| {
        assert_eq!(address, 0x3000_0001);
        false
    }));
    assert_eq!(word(&dma, 0x4002_0000), 0x18);
    assert_eq!(word(&dma, 0x4002_0010), 0x0010_0504);
    assert!(dma.irq_asserted());
    assert!(!dma.usart3_rx(3, |_, _| unreachable!()));
    set(&mut dma, 0x4002_0008, 8);
    assert!(!dma.irq_asserted());
    assert_eq!(word(&dma, 0x4002_0000), 0x10);
    let old = dma;
    assert_eq!(
        dma.write(0x4002_0010, &0x0010_0505_u32.to_le_bytes()),
        Err(RegisterError::State)
    );
    assert_eq!(dma, old);
    set(&mut dma, 0x4002_0008, 0x3d);
    set(&mut dma, 0x4002_001c, 0x3000_0020);
    set(&mut dma, 0x4002_0010, 0x0010_0411);
    for index in 0..2 {
        assert!(dma.usart3_rx(7, |address, _| {
            assert_eq!(address, 0x3000_0020 + index);
            true
        }));
    }
    assert_eq!(word(&dma, 0x4002_0000), 0x30);
    assert!(dma.irq_asserted());
}

#[test]
fn protected_registers_survive_writes_and_a_stop_reports_the_partial_count() {
    let mut dma = configured(10);
    set(&mut dma, 0x4002_0010, 0x0013_0011);
    for address in [0x4002_0014, 0x4002_0018, 0x4002_001c] {
        let before = word(&dma, address);
        set(&mut dma, address, 0);
        assert_eq!(word(&dma, address), before);
    }
    for _ in 0..3 {
        assert!(dma.usart3_rx(0, |address, _| {
            assert_eq!(address, 0x3000_0000);
            true
        }));
    }
    set(&mut dma, 0x4002_0010, 0x0013_0010);
    assert_eq!(word(&dma, 0x4002_0014), 7);
    assert_eq!(word(&dma, 0x4002_0000), 0x20);
    assert!(dma.irq_asserted());
    set(&mut dma, 0x4002_0010, 0x0013_0000);
    assert!(!dma.irq_asserted());
}

#[test]
fn unsupported_configuration_and_access_fail_before_any_mutation() {
    let mut dma = configured(4);
    assert_eq!(word(&Dma1Stream0::default(), 0x4002_0024), 0x21);
    for (address, value) in [
        (0x4002_0800, 46_u32),
        (0x4002_0800, 0x1002d),
        (0x4002_0010, 0x41d),
        (0x4002_0010, 0x0010_045d),
        (0x4002_0010, 0x0010_0c1d),
        (0x4002_0014, 65536),
        (0x4002_0024, 4),
        (0x4002_0008, 2),
    ] {
        let before = dma;
        assert_eq!(
            dma.write(address, &value.to_le_bytes()),
            Err(RegisterError::Configuration)
        );
        assert_eq!(dma, before);
    }
    let before = dma;
    let mut dst = [1; 4];
    assert_eq!(dma.read(0x4002_0008, &mut dst), Err(RegisterError::Access));
    assert_eq!(dst, [1; 4]);
    assert_eq!(dma.write(0x4002_0000, &[0; 4]), Err(RegisterError::Access));
    assert_eq!(dma.write(0x4002_0801, &[0; 2]), Err(RegisterError::Access));
    assert_eq!(dma.write(0x4002_0010, &[1]), Err(RegisterError::Access));
    assert_eq!(dma.write(0x4002_0028, &[0; 4]), Err(RegisterError::Access));
    assert_eq!(dma, before);
}

#[test]
fn the_largest_even_block_can_end_on_the_last_address_without_wrapping() {
    let mut dma = configured(65_534);
    set(&mut dma, 0x4002_001c, 0xffff_0003);
    assert_eq!(
        dma.write(0x4002_0010, &0x0010_0401_u32.to_le_bytes()),
        Err(RegisterError::Configuration)
    );
    set(&mut dma, 0x4002_001c, 0xffff_0002);
    set(&mut dma, 0x4002_0010, 0x0010_0401);
    for index in 0..65_534 {
        assert!(dma.usart3_rx(0, |address, _| {
            assert_eq!(address, 0xffff_0002 + index);
            true
        }));
    }
    assert_eq!(word(&dma, 0x4002_0000), 0x30);
    assert_eq!(word(&dma, 0x4002_0014), 0);
    assert!(!dma.irq_asserted());
}

#[test]
fn only_the_documented_serial_receive_subset_is_accepted_at_enable() {
    let mut dma = configured(3);
    let start = 0x0010_041d_u32.to_le_bytes();
    assert_eq!(
        dma.write(0x4002_0010, &start),
        Err(RegisterError::Configuration)
    );
    set(&mut dma, 0x4002_0014, 4);
    set(&mut dma, 0x4002_0018, 0x4000_4828);
    assert_eq!(
        dma.write(0x4002_0010, &start),
        Err(RegisterError::Configuration)
    );
    set(&mut dma, 0x4002_0018, 0x4000_4824);
    set(&mut dma, 0x4002_0024, 3);
    assert_eq!(word(&dma, 0x4002_0024), 0x23);
    dma.write(0x4002_0010, &start).unwrap();
    set(&mut dma, 0x4002_0024, 0x81);
    assert_eq!(word(&dma, 0x4002_0024), 0xa3);
    let enabled = dma;
    assert_eq!(
        dma.write(0x4002_0010, &0x0010_051d_u32.to_le_bytes()),
        Err(RegisterError::State)
    );
    assert_eq!(dma, enabled);
}

#[test]
fn a_single_stop_store_leaves_protected_priority_and_increment_fields_intact() {
    let mut dma = configured(4);
    set(&mut dma, 0x4002_0800, 0x22d);
    assert_eq!(word(&dma, 0x4002_0800), 0x22d);
    set(&mut dma, 0x4002_0010, 0x0013_0415);
    assert!(dma.usart3_rx(1, |_, _| true));
    set(&mut dma, 0x4002_0010, 0x14);
    assert_eq!(word(&dma, 0x4002_0010) & 0x30401, 0x30400);
    assert_eq!(word(&dma, 0x4002_0014), 3);
    assert_eq!(word(&dma, 0x4002_0000), 0x20);
    assert!(dma.irq_asserted());
}
