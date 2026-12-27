//! RM0468 Rev 3 Table 7, Table 118, §§15.3.4, 15.3.9–10, 15.3.14–16,
//! 15.3.19–20, 15.4–5, 17.3.2, 17.4.4, 17.6.1 and 53.8.12.

use plimsoll::stm32h723::{Dma1Stream0, Interrupts, RegisterError, RxEvent};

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
        (0x4002_0800, 47_u32),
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
    assert_eq!(dma.write(0x4002_00d0, &[0; 4]), Err(RegisterError::Access));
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

#[test]
fn each_stream_has_its_own_flags_clear_mask_and_vector() {
    use plimsoll::stm32h723::{Exception, Interrupts};
    for (i, irq) in [11_u16, 12, 13, 14, 15, 16, 17, 47].into_iter().enumerate() {
        let mut io = Interrupts::default();
        let shift = [0, 6, 16, 22][i % 4];
        let bank = if i < 4 { 0x4002_0000 } else { 0x4002_0004 };
        let cr = 0x4002_0010 + 24 * i as u32;
        for (addr, value) in [
            (0xe000_e100 + 4 * u32::from(irq / 32), 1_u32 << (irq % 32)),
            (0x4002_0800 + 4 * i as u32, 45),
            (cr + 8, 0x4000_4824),
            (cr + 4, 2),
            (cr, 0x0010_0019),
        ] {
            io.write(addr, &value.to_le_bytes()).unwrap();
        }
        for b in [1, 2] {
            assert!(io.usart3_rx(b, |_, _| true).unwrap());
        }
        let mut flags = [0; 4];
        io.read(bank, &mut flags).unwrap();
        assert_eq!(u32::from_le_bytes(flags), 0x30 << shift);
        assert_eq!(io.select(false).unwrap().0, Exception::External(irq));
        io.write(bank + 8, &(0x3d_u32 << shift).to_le_bytes())
            .unwrap();
        io.read(bank, &mut flags).unwrap();
        assert_eq!(flags, [0; 4]);
    }
}

#[test]
fn an_active_request_cannot_be_routed_to_two_streams() {
    let mut dma = configured(2);
    set(&mut dma, 0x4002_0010, 0x0010_0001);
    set(&mut dma, 0x4002_0804, 45);
    set(&mut dma, 0x4002_0030, 0x4000_4824);
    let old = dma;
    assert_eq!(
        dma.write(0x4002_0028, &0x0010_0001_u32.to_le_bytes()),
        Err(RegisterError::State)
    );
    assert_eq!(old, dma);
}

fn duplex(priority: u32) -> plimsoll::stm32h723::Interrupts {
    let mut io = plimsoll::stm32h723::Interrupts::default();
    for (addr, value) in [
        (0x4000_480c, 64_u32),
        (0x4000_4800, 0x2000_000d),
        (0x4002_0800, 45),
        (0x4002_0018, 0x4000_4824),
        (0x4002_0014, 2),
        (0x4002_0010, 0x0011_0401),
        (0x4002_081c, 46),
        (0x4002_00c0, 0x4000_4828),
        (0x4002_00bc, 18),
        (0x4002_00c4, 0x3000_0100),
        (0x4002_00b8, 0x0010_0445 | priority << 16),
    ] {
        io.write(addr, &value.to_le_bytes()).unwrap();
    }
    io
}

#[test]
fn priority_then_stream_number_selects_one_request_per_grant() {
    for priority in 0..4 {
        let mut io = duplex(priority);
        io.write(0x4000_4808, &0xc0_u32.to_le_bytes()).unwrap();
        io.usart3_input(plimsoll::stm32h723::RxEvent::Byte(5))
            .unwrap();
        let mut rx = None;
        let mut tx = None;
        assert!(
            io.grant_dma(
                |addr| {
                    tx = Some(addr);
                    Some(9)
                },
                |addr, b| {
                    rx = Some((addr, b));
                    true
                }
            )
            .unwrap()
        );
        assert_eq!(rx, (priority <= 1).then_some((0, 5)));
        assert_eq!(tx, (priority > 1).then_some(0x3000_0100));
    }
}

#[test]
fn tx_waits_for_dmat_and_space_and_a_failed_read_never_reaches_tdr() {
    let mut io = duplex(0);
    assert!(
        !io.grant_dma(|_| unreachable!(), |_, _| unreachable!())
            .unwrap()
    );
    io.write(0x4000_4808, &0x80_u32.to_le_bytes()).unwrap();
    for i in 0..17 {
        assert!(
            io.grant_dma(
                |a| {
                    assert_eq!(a, 0x3000_0100 + i);
                    Some(1)
                },
                |_, _| unreachable!()
            )
            .unwrap()
        );
    }
    assert!(
        !io.grant_dma(|_| unreachable!(), |_, _| unreachable!())
            .unwrap()
    );
    io.advance_usart3_tx(160).unwrap();
    assert!(
        io.grant_dma(
            |a| {
                assert_eq!(a, 0x3000_0111);
                None
            },
            |_, _| unreachable!()
        )
        .unwrap()
    );
    io.advance_usart3_tx(16 * 160).unwrap();
    let mut buf = [0; 4];
    io.read(0x4002_0004, &mut buf).unwrap();
    assert_eq!(u32::from_le_bytes(buf), 0x18 << 22);
    io.read(0x4000_481c, &mut buf).unwrap();
    assert_ne!(u32::from_le_bytes(buf) & 64, 0);
}

#[test]
fn software_priority_decides_between_the_two_serial_ports() {
    // RM0468 Rev 3 §15.3.6. USART3 RX on stream 0, UART5 RX on stream 5.
    for (stream0, stream5, first) in [(0, 0, 3), (0, 1, 5), (1, 0, 3), (3, 3, 3), (2, 3, 5)] {
        let mut io = Interrupts::default();
        for (port, stream, request, priority) in
            [(0x4000_4800, 0, 45, stream0), (0x4000_5000, 5, 65, stream5)]
        {
            let base = 0x4002_0010 + 24 * stream;
            for (address, value) in [
                (port + 0xc, 64),
                (port + 8, 0x40),
                (port, 0x2000_0005),
                (0x4002_0800 + 4 * stream, request),
                (base + 4, 2),
                (base + 8, port + 0x24),
                (base + 12, 0x3000_0000 + 8 * stream),
                (base, 0x0010_0411 | (priority << 16)),
            ] {
                io.write(address, &u32::to_le_bytes(value)).unwrap();
            }
        }
        io.usart3_input(RxEvent::Byte(3)).unwrap();
        io.uart5_input(RxEvent::Byte(5)).unwrap();
        let mut order = Vec::new();
        for _ in 0..2 {
            let granted = io.grant_dma(
                |_| unreachable!(),
                |address, byte| {
                    let stream = if byte == 3 { 0 } else { 5 };
                    assert_eq!(address, 0x3000_0000 + 8 * stream);
                    order.push(byte);
                    true
                },
            );
            assert!(granted.unwrap());
        }
        assert!(
            !io.grant_dma(|_| unreachable!(), |_, _| unreachable!())
                .unwrap()
        );
        assert_eq!(order, [first, 8 - first]);
    }
}

#[test]
fn a_stream_cannot_run_with_another_ports_data_register() {
    for (request, address) in [(45, 0x4000_5024_u32), (65, 0x4000_4824)] {
        let mut dma = Dma1Stream0::default();
        set(&mut dma, 0x4002_0800, request);
        set(&mut dma, 0x4002_0014, 2);
        set(&mut dma, 0x4002_0018, address);
        let before = dma;
        assert_eq!(
            dma.write(0x4002_0010, &0x0010_0401_u32.to_le_bytes()),
            Err(RegisterError::Configuration)
        );
        assert_eq!(dma, before);
    }
}
