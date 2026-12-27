//! RM0468 Rev 3 §§53.5.4–6, 53.5.19 and 53.8.9. FIFO order, cancellation and full duplex.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Interrupts, RxEvent};

fn read(io: &mut Interrupts, addr: u32) -> u32 {
    let mut data = [0; 4];
    io.read(addr, &mut data).unwrap();
    u32::from_le_bytes(data)
}

fn write(io: &mut Interrupts, addr: u32, value: u32) {
    io.write(addr, &value.to_le_bytes()).unwrap();
}

fn receiver() -> Interrupts {
    let mut io = Interrupts::default();
    write(&mut io, 0x4000_480c, 64);
    write(&mut io, 0x4000_4800, 0x2000_0005);
    io
}

#[kani::proof]
#[kani::unwind(19)]
fn overrun_drops_only_the_eighteenth_and_a_freed_slot_goes_to_the_tail() {
    let bytes: [u8; 19] = kani::any();
    let mut io = receiver();
    for &byte in &bytes[..17] {
        io.usart3_input(RxEvent::Byte(byte)).unwrap();
    }
    assert_eq!(read(&mut io, 0x4000_481c) & 0x0100_0028, 0x0100_0020);
    io.usart3_input(RxEvent::Byte(bytes[17])).unwrap();
    assert_eq!(read(&mut io, 0x4000_481c) & 0x0100_0028, 0x0100_0028);
    assert_eq!(read(&mut io, 0x4000_4824), u32::from(bytes[0]));
    write(&mut io, 0x4000_4820, 8);
    io.usart3_input(RxEvent::Byte(bytes[18])).unwrap();
    for &byte in &bytes[1..17] {
        assert_eq!(read(&mut io, 0x4000_4824), u32::from(byte));
    }
    assert_eq!(read(&mut io, 0x4000_4824), u32::from(bytes[18]));
    assert_eq!(read(&mut io, 0x4000_481c) & 0x0500_0028, 0);
}

#[kani::proof]
fn a_cancelled_stream_cannot_steal_the_next_character_or_modify_its_buffer() {
    let mut io = receiver();
    let a: u8 = kani::any();
    let b: u8 = kani::any();
    let take_first: bool = kani::any();
    let mut memory: [u8; 2] = kani::any();
    let before = memory;
    write(&mut io, 0x4002_0800, 0x22d);
    write(&mut io, 0x4002_0018, 0x4000_4824);
    write(&mut io, 0x4002_001c, 0x3000_0000);
    write(&mut io, 0x4002_0014, 2);
    write(&mut io, 0x4002_0010, 0x0013_0415);
    write(&mut io, 0x4000_4808, 0x41);
    if take_first {
        io.usart3_input(RxEvent::Byte(a)).unwrap();
        assert!(
            io.service_usart3_dma(|addr, byte| {
                memory[(addr - 0x3000_0000) as usize] = byte;
                true
            })
            .unwrap()
        );
    }
    write(&mut io, 0x4002_0010, 0x14);
    io.usart3_input(RxEvent::Byte(b)).unwrap();
    assert!(!io.service_usart3_dma(|_, _| unreachable!()).unwrap());
    assert_eq!(read(&mut io, 0x4000_4824), u32::from(b));
    assert_eq!(memory, [if take_first { a } else { before[0] }, before[1]]);
    assert_eq!(read(&mut io, 0x4002_0014), 2 - u32::from(take_first));
}

#[kani::proof]
#[kani::unwind(4)]
fn receiving_and_clearing_idle_preserves_every_tx_sample_and_completion() {
    let mut io = Interrupts::default();
    let first: u8 = kani::any();
    let second: u8 = kani::any();
    let received: u8 = kani::any();
    let at: u32 = kani::any();
    write(&mut io, 0x4000_480c, 64);
    write(&mut io, 0x4000_4800, 0x2000_000d);
    write(&mut io, 0x4000_4828, first.into());
    write(&mut io, 0x4000_4828, second.into());
    io.advance_usart3_tx(at).unwrap();

    io.usart3_input(RxEvent::Byte(received)).unwrap();
    io.usart3_input(RxEvent::Idle).unwrap();
    assert_eq!(read(&mut io, 0x4000_481c) & 0x30, 0x30);
    write(&mut io, 0x4000_4820, 0x10);
    assert_eq!(read(&mut io, 0x4000_4824), u32::from(received));

    let frames = (1 << 19) | (u32::from(second) << 11) | (1 << 9) | (u32::from(first) << 1);
    let expected = at >= 320 || frames & (1 << (at / 16)) != 0;
    assert_eq!(io.usart3_tx_high(), Some(expected));
    let status = read(&mut io, 0x4000_481c);
    assert_eq!(status & (1 << 23) != 0, at >= 160);
    assert_eq!(status & 0x40 != 0, at >= 320);
    assert_eq!(status & 0x30, 0);
    io.advance_usart3_tx(320_u32.saturating_sub(at)).unwrap();
    assert_eq!(read(&mut io, 0x4000_481c) & 0x40, 0x40);
}
