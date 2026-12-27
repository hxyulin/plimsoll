//! STM32H723 USART3. RM0468 Rev 3 Tables 7, 140, 418 and §§53.5.4, 6, 19 and 53.8.
use plimsoll::stm32h723::{Exception, Interrupts, RegisterError, RxEvent};

fn write(io: &mut Interrupts, addr: u32, val: u32) {
    io.write(addr, &val.to_le_bytes()).unwrap();
}

fn word(io: &mut Interrupts, addr: u32) -> u32 {
    let mut bytes = [0; 4];
    io.read(addr, &mut bytes).unwrap();
    u32::from_le_bytes(bytes)
}

fn receiver() -> Interrupts {
    let mut io = Interrupts::default();
    assert_eq!(word(&mut io, 0x4000_481c), 0xc0);
    write(&mut io, 0x4000_480c, 16);
    write(&mut io, 0x4000_4800, 0x2000_0005);
    io
}

#[test]
fn the_seventeenth_byte_fits_and_the_eighteenth_cannot_replace_the_oldest() {
    let mut io = receiver();
    for count in 1..=18 {
        io.usart3_input(RxEvent::Byte(count)).unwrap();
        let isr = word(&mut io, 0x4000_481c);
        assert_eq!(isr & (1 << 26) != 0, count >= 2);
        assert_eq!(isr & (1 << 24) != 0, count >= 17);
        assert_eq!(isr & 8 != 0, count == 18);
    }
    for expected in 1..=17 {
        assert_ne!(word(&mut io, 0x4000_481c) & 32, 0);
        let mut byte = [0];
        io.read(0x4000_4824, &mut byte).unwrap();
        assert_eq!(byte, [expected]);
        assert_eq!(word(&mut io, 0x4000_481c) & (1 << 24), 0);
    }
    assert_eq!(word(&mut io, 0x4000_481c) & 0x3f, 8);
    write(&mut io, 0x4000_4820, 8);
    assert_eq!(word(&mut io, 0x4000_481c) & 0x3f, 0);
}

#[test]
fn an_idle_interrupt_requires_new_data_to_rearm_and_acknowledging_it_does_not_pop_data() {
    let mut io = receiver();
    write(&mut io, 0xe000_e104, 1 << 7);
    write(&mut io, 0x4000_4800, 0x2000_0015);
    io.usart3_input(RxEvent::Byte(0x51)).unwrap();
    assert_eq!(io.select(false), None);
    io.usart3_input(RxEvent::Idle).unwrap();
    assert_eq!(io.select(false), Some((Exception::External(39), 0xdc)));
    io.accept(Exception::External(39), false).unwrap();
    write(&mut io, 0x4000_4820, 0x10);
    io.complete(Exception::External(39)).unwrap();
    io.usart3_input(RxEvent::Idle).unwrap();
    assert_eq!(io.select(false), None);
    assert_eq!(word(&mut io, 0x4000_4824), 0x51);
    io.usart3_input(RxEvent::Byte(0x52)).unwrap();
    io.usart3_input(RxEvent::Idle).unwrap();
    assert_eq!(io.select(true), None);
    assert_eq!(io.select(false), Some((Exception::External(39), 0xdc)));
}

#[test]
fn a_request_waits_for_dmar_and_a_routed_stream_and_only_an_acknowledged_read_pops() {
    let mut io = receiver();
    write(&mut io, 0x4002_0018, 0x4000_4824);
    write(&mut io, 0x4002_001c, 0x3000_0100);
    write(&mut io, 0x4002_0014, 2);
    write(&mut io, 0x4002_0010, 0x0010_0415);
    io.usart3_input(RxEvent::Byte(0x35)).unwrap();
    io.usart3_input(RxEvent::Byte(0x81)).unwrap();
    assert!(!io.service_usart3_dma(|_, _| unreachable!()).unwrap());
    write(&mut io, 0x4000_4808, 0x41);
    assert!(!io.service_usart3_dma(|_, _| unreachable!()).unwrap());
    write(&mut io, 0x4002_0800, 0x22d);
    assert!(
        io.service_usart3_dma(|addr, b| (addr, b) == (0x3000_0100, 0x35))
            .unwrap()
    );
    assert_eq!(word(&mut io, 0x4002_0014), 1);
    assert!(io.service_usart3_dma(|_, _| false).unwrap());
    assert_eq!(word(&mut io, 0x4002_0000), 0x18);
    assert_eq!(word(&mut io, 0x4000_481c) & 32, 0);
    io.usart3_input(RxEvent::Byte(0xb2)).unwrap();
    assert!(!io.service_usart3_dma(|_, _| unreachable!()).unwrap());
    assert_eq!(word(&mut io, 0x4000_4824), 0xb2);
}

#[test]
fn serial_errors_during_dma_are_reported_without_issuing_a_request_for_bad_data() {
    let mut io = receiver();
    write(&mut io, 0xe000_e104, 1 << 7);
    write(&mut io, 0x4000_4808, 0x40);
    io.usart3_input(RxEvent::FramingError).unwrap();
    assert_eq!(io.select(false), None);
    write(&mut io, 0x4000_4808, 0x41);
    io.accept(Exception::External(39), false).unwrap();
    io.usart3_input(RxEvent::Noise).unwrap();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x3f, 6);
    write(&mut io, 0x4000_4820, 2);
    assert_eq!(word(&mut io, 0x4000_481c) & 0x3f, 4);
    io.complete(Exception::External(39)).unwrap();
    assert_eq!(io.select(false), Some((Exception::External(39), 0xdc)));
}

#[test]
fn an_invalid_transfer_cannot_consume_a_byte_or_acknowledge_a_flag() {
    let mut io = receiver();
    io.usart3_input(RxEvent::Byte(0x71)).unwrap();
    io.usart3_input(RxEvent::Idle).unwrap();
    let before = io.clone();
    for (addr, value) in [
        (0x4000_4820, 0x0040_0010_u32),
        (0x4000_4800, 5),
        (0x4000_4808, 0x2000),
        (0x4000_480c, 32),
        (0x4000_482c, 3),
        (0x4000_4804, 0x2000),
    ] {
        assert!(io.write(addr, &value.to_le_bytes()).is_err());
    }
    let mut bytes = [0x41; 3];
    assert_eq!(io.read(0x4000_4824, &mut bytes), Err(RegisterError::Access));
    assert_eq!(bytes, [0x41; 3]);
    assert_eq!(io, before);
    write(&mut io, 0x4000_4800, 0x2000_0004);
    assert_eq!(word(&mut io, 0x4000_481c) & 0x3f, 0);
    assert_eq!(io.usart3_input(RxEvent::Byte(1)), Err(RegisterError::State));
    write(&mut io, 0x4000_480c, 15);
    assert!(
        io.write(0x4000_4800, &0x2000_0005u32.to_le_bytes())
            .is_err()
    );
}

#[test]
fn clearing_tx_flags_leaves_the_receive_interrupt_active_until_rdr_is_empty() {
    let mut io = receiver();
    write(&mut io, 0xe000_e104, 1 << 7);
    write(&mut io, 0x4000_4800, 0x2000_0025);
    io.usart3_input(RxEvent::Byte(0x90)).unwrap();
    io.accept(Exception::External(39), false).unwrap();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0060, 0x0080_0060);
    write(&mut io, 0x4000_4820, 0x60);
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0060, 0x20);
    io.complete(Exception::External(39)).unwrap();
    io.accept(Exception::External(39), false).unwrap();
    let mut bytes = [0; 2];
    io.read(0x4000_4824, &mut bytes).unwrap();
    assert_eq!(bytes, [0x90, 0]);
    io.complete(Exception::External(39)).unwrap();
    assert_eq!(io.select(false), None);
}

fn duplex() -> Interrupts {
    let mut io = Interrupts::default();
    write(&mut io, 0x4000_480c, 64);
    write(&mut io, 0x4000_4800, 0x2000_000d);
    write(&mut io, 0xe000_e104, 1 << 7);
    io
}

#[test]
fn the_two_directions_share_irq_39_but_acknowledge_independently() {
    let mut io = duplex();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0060_0000, 0x0060_0000);
    io.write(0x4000_4828, &[0x51]).unwrap();
    write(&mut io, 0x4000_4800, 0x2000_005d);
    io.usart3_input(RxEvent::Byte(0xfa)).unwrap();
    io.advance_usart3_tx(159).unwrap();
    assert_eq!(io.select(false), None);
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0040, 0x0080_0000);
    io.usart3_input(RxEvent::Idle).unwrap();
    io.advance_usart3_tx(1).unwrap();

    for (first, second) in [(0x10, 0x40), (0x40, 0x10)] {
        let mut branch = io.clone();
        let irq = Exception::External(39);
        assert_eq!(branch.select(false), Some((irq, 0xdc)));
        branch.accept(irq, false).unwrap();
        write(&mut branch, 0x4000_4820, first);
        assert_eq!(word(&mut branch, 0x4000_481c) & 0x50, second);
        branch.complete(irq).unwrap();
        assert_eq!(branch.select(false), Some((irq, 0xdc)));
        branch.accept(irq, false).unwrap();
        write(&mut branch, 0x4000_4820, second);
        branch.complete(irq).unwrap();
        assert_eq!(branch.select(false), None);
        assert_eq!(word(&mut branch, 0x4000_4824), 0xfa);
    }
}

#[test]
fn the_transmit_fifo_has_sixteen_places_in_addition_to_the_shift_register() {
    let mut io = duplex();
    for count in 1_u8..=17 {
        io.write(0x4000_4828, &[count]).unwrap();
        let status = word(&mut io, 0x4000_481c);
        assert_eq!(status & 0x40, 0);
        assert_eq!(status & (1 << 23) != 0, count == 1);
        assert_eq!(status & (1 << 27) != 0, count <= 15);
        assert_eq!(status & 0x80 != 0, count <= 16);
    }
    let full = io.clone();
    assert_eq!(io.write(0x4000_4828, &[18]), Err(RegisterError::State));
    assert_eq!(io, full);

    for byte in 1_u32..=18 {
        // Start, eight data bits least significant first, then one stop bit.
        let frame = (byte << 1) | 0x200;
        for bit in 0..10 {
            assert_eq!(io.usart3_tx_high(), Some(frame & (1 << bit) != 0));
            assert_eq!(word(&mut io, 0x4000_481c) & 0x40, 0);
            io.advance_usart3_tx(16).unwrap();
        }
        if byte == 1 {
            io.write(0x4000_4828, &18_u16.to_le_bytes()).unwrap();
        }
    }
    assert_eq!(io.usart3_tx_high(), Some(true));
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0880_00c0, 0x0880_00c0);
    write(&mut io, 0x4000_4820, 0x60);
    io.advance_usart3_tx(u32::MAX).unwrap();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0040, 0);
    write(&mut io, 0x4000_4828, 0x73);
    write(&mut io, 0x4000_4828, 0x67);
    io.advance_usart3_tx(319).unwrap();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0040, 0x0080_0000);
    io.advance_usart3_tx(u32::MAX).unwrap();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0040, 0x0080_0040);
}

#[test]
fn unsupported_transmit_writes_leave_the_entire_port_unchanged() {
    let mut io = receiver();
    let before = io.clone();
    assert_eq!(io.write(0x4000_4828, &[3]), Err(RegisterError::State));
    assert_eq!(io, before);
    let mut io = duplex();
    write(&mut io, 0x4000_4828, 0xaa);
    let before = io.clone();
    assert_eq!(io.write(0x4000_4828, &[0; 3]), Err(RegisterError::Access));
    assert_eq!(
        io.write(0x4000_4828, &[0, 1]),
        Err(RegisterError::Configuration)
    );
    assert_eq!(
        io.write(0x4000_4800, &0x2000_0005u32.to_le_bytes()),
        Err(RegisterError::State)
    );
    assert_eq!(io, before);
}

// Assumes a cleared TXFE stays clear while the FIFO is empty. The manual does not say.
#[test]
fn software_clearing_txfe_withholds_tc_until_a_new_write() {
    let mut io = duplex();
    write(&mut io, 0x4000_4828, 0xf0);
    io.advance_usart3_tx(159).unwrap();
    write(&mut io, 0x4000_4820, 1 << 5);
    io.advance_usart3_tx(1).unwrap();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0040, 0);
    write(&mut io, 0x4000_4828, 0xeb);
    io.advance_usart3_tx(160).unwrap();
    assert_eq!(word(&mut io, 0x4000_481c) & 0x0080_0040, 0x0080_0040);
}

#[test]
fn fifo_interrupts_follow_each_threshold_as_queued_bytes_drain() {
    for (cr1, cr3, frames) in [
        (0x80, 0, 1),
        (0, 1 << 23, 2),
        (1 << 30, 0, 16),
        (0x40, 0, 17),
    ] {
        let mut io = duplex();
        for byte in 0..17 {
            write(&mut io, 0x4000_4828, byte);
        }
        write(&mut io, 0x4000_4800, 0x2000_000d | cr1);
        write(&mut io, 0x4000_4808, cr3);
        io.advance_usart3_tx(160 * frames - 1).unwrap();
        assert_eq!(io.select(false), None);
        io.advance_usart3_tx(1).unwrap();
        assert_eq!(io.select(false), Some((Exception::External(39), 0xdc)));
    }
}

// RM0468 Rev 3 Tables 7, 98, 140, 422 and §§53.5.6, 53.8.2–4, 53.8.9–11.
fn dbus() -> Interrupts {
    let mut io = receiver();
    write(&mut io, 0x4000_500c, 640);
    write(&mut io, 0x4000_5004, 0x2000);
    write(&mut io, 0x4000_5008, 0x41);
    write(&mut io, 0x4000_5000, 0x2000_1405);
    io
}

#[test]
fn uart5_checks_even_parity_and_only_the_first_stop_bit() {
    let mut io = dbus();
    write(&mut io, 0xe000_e104, 1 << 21);
    for byte in 0..=255u16 {
        let parity = (0..8).fold(0, |p, bit| p ^ ((byte >> bit) & 1));
        let frame = (byte << 1) | (parity << 9) | 0x400;
        io.uart5_input(RxEvent::Frame8E2(frame)).unwrap();
        assert_eq!(word(&mut io, 0x4000_501c) & 0x23, 0x20);
        assert_eq!(word(&mut io, 0x4000_5024), u32::from(byte));
        io.uart5_input(RxEvent::Frame8E2(frame ^ 0x200)).unwrap();
        assert_eq!(word(&mut io, 0x4000_501c) & 0x23, 1);
        assert_eq!(io.select(false), None);
        write(&mut io, 0x4000_5020, 1);
    }
    write(&mut io, 0x4000_5000, 0x2000_1505);
    write(&mut io, 0x4000_5008, 64);
    io.uart5_input(RxEvent::Frame8E2(0x800)).unwrap();
    assert_eq!(word(&mut io, 0x4000_501c) & 3, 2);
    assert_eq!(io.select(false), None);
    io.uart5_input(RxEvent::Frame8E2(0xe00)).unwrap();
    assert_eq!(io.select(false), Some((Exception::External(53), 0x114)));
    write(&mut io, 0x4000_5020, 1);
    assert_eq!(word(&mut io, 0x4000_501c) & 3, 2);
}

#[test]
fn only_the_routed_receiver_supplies_dma() {
    let mut io = dbus();
    write(&mut io, 0x4000_4808, 64);
    write(&mut io, 0x4002_0018, 0x4000_5024);
    write(&mut io, 0x4002_001c, 0x3000_0000);
    write(&mut io, 0x4002_0014, 2);
    write(&mut io, 0x4002_0800, 65);
    write(&mut io, 0x4002_0010, 0x0010_0415);
    io.usart3_input(RxEvent::Byte(7)).unwrap();
    assert!(!io.service_usart3_dma(|_, _| panic!()).unwrap());
    io.uart5_input(RxEvent::Frame8E2(0xe00)).unwrap();
    assert!(!io.service_uart5_dma(|_, _| panic!()).unwrap());
    io.uart5_input(RxEvent::Frame8E2(0xf00)).unwrap();
    assert!(
        io.service_uart5_dma(|addr, byte| {
            assert_eq!((addr, byte), (0x3000_0000, 128));
            true
        })
        .unwrap()
    );
    assert_eq!(word(&mut io, 0x4002_0014), 1);
    assert_eq!(word(&mut io, 0x4000_4824), 7);
    assert_eq!(word(&mut io, 0x4000_501c) & 0x20, 0);
}

#[test]
fn unsupported_uart5_formats_leave_the_receiver_unchanged() {
    let mut io = Interrupts::default();
    write(&mut io, 0x4000_500c, 640);
    let before = io.clone();
    assert!(
        io.write(0x4000_5000, &0x2000_000du32.to_le_bytes())
            .is_err()
    );
    assert_eq!(io, before);
    write(&mut io, 0x4000_5004, 0x2000);
    let before = io.clone();
    for cr1 in [0x2000_0405u32, 0x2000_1005, 0x2000_1605] {
        assert!(io.write(0x4000_5000, &cr1.to_le_bytes()).is_err());
        assert_eq!(io, before);
    }
    let mut io = dbus();
    let before = io.clone();
    for bits in [0xc01, 0x1c00] {
        assert_eq!(
            io.uart5_input(RxEvent::Frame8E2(bits)),
            Err(RegisterError::Configuration)
        );
        assert_eq!(io, before);
    }
}
