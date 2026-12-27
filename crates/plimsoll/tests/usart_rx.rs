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
