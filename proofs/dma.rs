//! Two direct-mode requests, RM0468 Rev 3 §§15.3.4, 15.3.9–10, 15.3.19–20 and 15.4–5.
#![forbid(unsafe_code)]

#[path = "../crates/plimsoll/src/lib.rs"]
pub mod plimsoll;

use plimsoll::stm32h723::{Dma1, DmaBeat};

fn read(stream: &Dma1, address: u32) -> u32 {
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

    let mut stream = Dma1::default();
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

#[kani::proof]
#[kani::unwind(10)]
fn a_grant_and_flag_clear_leave_the_other_stream_and_buffer_intact() {
    let mut io = Dma1::default();
    let tx_first: bool = kani::any();
    let success: bool = kani::any();
    let input: [u8; 2] = kani::any();
    let tx: [u8; 2] = kani::any();
    let mut rx: [u8; 2] = kani::any();
    let initial = rx;
    let mut set = |a, v: u32| io.write(a, &v.to_le_bytes()).unwrap();
    set(0x4002_0800, 45);
    set(0x4002_0018, 0x4000_4824);
    set(0x4002_001c, 0x3000_0000);
    set(0x4002_0014, 2);
    set(0x4002_0010, 0x0010_041d);
    set(0x4002_0804, 46);
    set(0x4002_0030, 0x4000_4828);
    set(0x4002_0034, 0x3000_0010);
    set(0x4002_002c, 2);
    let tx_cr = 0x0010_045d | (u32::from(tx_first) << 16);
    set(0x4002_0028, tx_cr);

    // Prime both streams with a sticky half-transfer flag.
    assert!(io.usart3_rx(input[0], |a, b| {
        assert_eq!(a, 0x3000_0000);
        rx[0] = b;
        true
    }));
    assert_eq!(
        io.grant(
            None,
            true,
            |a| {
                assert_eq!(a, 0x3000_0010);
                Some(tx[0])
            },
            |_, _| unreachable!()
        ),
        Some(DmaBeat::Transmit(tx[0]))
    );
    assert_eq!(read(&io, 0x4002_0000), 0x410);
    let mut loaded = false;
    let beat = io.grant(
        Some(input[1]),
        true,
        |a| {
            assert!(tx_first);
            assert_eq!(a, 0x3000_0011);
            loaded = true;
            success.then_some(tx[1])
        },
        |a, b| {
            assert!(!tx_first);
            assert_eq!(a, 0x3000_0001);
            if success {
                rx[1] = b;
            }
            success
        },
    );
    assert_eq!(
        beat,
        Some(if !tx_first {
            DmaBeat::Receive
        } else if success {
            DmaBeat::Transmit(tx[1])
        } else {
            DmaBeat::ReadError
        })
    );
    assert_eq!(loaded, tx_first);
    assert_eq!(
        rx,
        [
            input[0],
            if !tx_first && success {
                input[1]
            } else {
                initial[1]
            }
        ]
    );
    let shift = if tx_first { 6 } else { 0 };
    let flags = 0x410 | ((if success { 32 } else { 8 }) << shift);
    assert_eq!(read(&io, 0x4002_0000), flags);
    let clear = (kani::any::<u32>() & 0x3d) << shift;
    io.write(0x4002_0008, &clear.to_le_bytes()).unwrap();
    assert_eq!(read(&io, 0x4002_0000), flags & !clear);
    let (cr, mux, control, base, par, request) = if tx_first {
        (
            0x4002_0010,
            0x4002_0800,
            0x0010_041d,
            0x3000_0000,
            0x4000_4824,
            45,
        )
    } else {
        (
            0x4002_0028,
            0x4002_0804,
            tx_cr,
            0x3000_0010,
            0x4000_4828,
            46,
        )
    };
    assert_eq!(read(&io, cr), control);
    assert_eq!(read(&io, cr + 4), 1);
    assert_eq!(read(&io, cr + 8), par);
    assert_eq!(read(&io, cr + 12), base);
    assert_eq!(read(&io, cr + 20), 0x21);
    assert_eq!(read(&io, mux), request);
}
