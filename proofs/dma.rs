//! Two direct-mode requests, RM0468 Rev 3 §§15.3.4, 15.3.9–10, 15.3.19–20 and 15.4–5.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::Dma1Stream0;

fn read(stream: &Dma1Stream0, address: u32) -> u32 {
    let mut buf = [0; 4];
    stream.read(address, &mut buf).unwrap();
    u32::from_le_bytes(buf)
}

#[kani::proof]
fn two_requests_preserve_order_and_only_enabled_uncleared_events_raise_the_irq() {
    let base: u32 = kani::any();
    let first: u8 = kani::any();
    let second: u8 = kani::any();
    let increment: bool = kani::any();
    let circular: bool = kani::any();
    let first_ok: bool = kani::any();
    let second_ok: bool = kani::any();
    let enables = kani::any::<u32>() & 0x1c;
    let clear = kani::any::<u32>() & 0x3d;
    kani::assume(!increment || base < u32::MAX);

    let mut stream = Dma1Stream0::default();
    stream.write(0x4002_0800, &[45, 0, 0, 0]).unwrap();
    stream.write(0x4002_0018, &[0x24, 0x48, 0, 0x40]).unwrap();
    stream.write(0x4002_001c, &base.to_le_bytes()).unwrap();
    stream.write(0x4002_0014, &[2, 0, 0, 0]).unwrap();
    let cr = 0x0010_0001 | enables | (u32::from(increment) << 10) | (u32::from(circular) << 8);
    stream.write(0x4002_0010, &cr.to_le_bytes()).unwrap();

    let mut beat = None;
    assert!(stream.usart3_rx(first, |address, byte| {
        beat = Some((address, byte));
        first_ok
    }));
    assert_eq!(beat, Some((base, first)));
    assert_eq!(read(&stream, 0x4002_0000), if first_ok { 0x10 } else { 8 });
    assert_eq!(
        stream.irq_asserted(),
        enables & (if first_ok { 8 } else { 4 }) != 0
    );

    beat = None;
    let consumed = stream.usart3_rx(second, |address, byte| {
        beat = Some((address, byte));
        second_ok
    });
    assert_eq!(consumed, first_ok);
    let expected = first_ok.then(|| (base + u32::from(increment), second));
    assert_eq!(beat, expected);
    assert_eq!(read(&stream, 0x4002_001c), base);
    let completed = first_ok && second_ok;
    let flags = if completed {
        0x30
    } else if first_ok {
        0x18
    } else {
        8
    };
    assert_eq!(read(&stream, 0x4002_0000), flags);
    assert_eq!(read(&stream, 0x4002_0010) & 1 != 0, completed && circular);
    if completed {
        assert_eq!(read(&stream, 0x4002_0014), if circular { 2 } else { 0 });
    }

    stream.write(0x4002_0008, &clear.to_le_bytes()).unwrap();
    assert_eq!(read(&stream, 0x4002_0000), flags & !clear);
    assert_eq!(
        stream.irq_asserted(),
        (flags & !clear) & (enables << 1) != 0
    );
}
