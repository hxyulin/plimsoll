use super::{Board, Case, Cpu, RxEvent, SRAM};

const UART: u32 = 0x4000_5000;
// DMA1 stream 5 and DMAMUX1 channel 5, as in Fleet.
const NDTR: u32 = 0x4002_008c;
const WAIT: u32 = 99 << 16;
const GOOD: u32 = (2 << 16) | 18;
const BAD: u32 = 3 << 16;
const ERR: u32 = 4 << 16;

// Centred DR16 channels and wheel, both switches up. Identify packets by mouse X.
fn packet(id: u8) -> [u8; 18] {
    [0, 4, 32, 0, 1, 0x58, id, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 4]
}

impl Board<'_> {
    fn grant(&mut self) -> bool {
        self.io
            .service_uart5_dma(|addr, byte| {
                let index = (addr - SRAM) as usize;
                assert!(index < 36);
                self.sram[index] = byte;
                true
            })
            .unwrap()
    }

    fn input(&mut self, event: RxEvent) {
        self.io.uart5_input(event).unwrap();
        while self.grant() {}
    }

    fn send_packet(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            let bits = 0xc00 | ((byte.count_ones() as u16 & 1) << 9) | (u16::from(byte) << 1);
            self.input(RxEvent::Frame8E2(bits));
        }
    }

    fn decision(&mut self, cpu: &mut Cpu) -> u32 {
        for _ in 0..4096 {
            assert_eq!(self.step(cpu), Ok(None), "pc {:#x}", cpu.pc());
            if self.checkpoint.take().is_some() {
                while self.grant() {}
            }
            if let Some(mark) = self.marker.take()
                && mark != 0x10000
            {
                return mark;
            }
        }
        panic!("no decision at {:#x}", cpu.pc())
    }
}

#[test]
fn uart5_loses_errors_and_idle_during_setup_but_rearms_after_recovery() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("dbus-{opt}.bin")).unwrap();
        let (mut b, mut c) = Board::boot(&flash, Case::Dbus);
        b.sram[36] = 0;
        for _ in 0..32768 {
            assert_eq!(b.step(&mut c), Ok(None));
            if b.marker.is_some() {
                break;
            }
        }
        assert_eq!(b.marker.take(), Some(0));
        assert_eq!(b.reg(UART), 0x2000_1405);
        assert_eq!(b.reg(UART + 4), 0x2000);
        assert_eq!(b.reg(UART + 12), 640);
        assert_eq!(b.reg(UART + 44), 0);
        assert_eq!(b.reg(0x5802_0c00) >> 4 & 3, 2);
        assert_eq!(b.reg(0x5802_0c20) >> 8 & 15, 8);
        assert_ne!(b.reg(0x5802_44e8) & (1 << 20), 0);
        println!("UART5 opt={opt}, initial read then rearm");
        sweep(b.clone(), c.clone(), opt);
        assert_eq!(b.decision(&mut c), WAIT);
        accepted(&mut b, &mut c);
        sweep(b, c, opt);
    }
}

fn accepted(b: &mut Board<'_>, c: &mut Cpu) {
    b.send_packet(&packet(4));
    b.input(RxEvent::Idle);
    assert_eq!(b.decision(c), GOOD);
    assert_eq!(&b.sram[..18], &packet(4));
}

// Supply an independent deadline while the line is quiet and no unread bytes remain.
fn cancel_in_gap(mut b: Board<'_>, mut c: Cpu) {
    b.sram[36] = 1;
    assert_eq!(b.decision(&mut c), 5 << 16);
    b.sram[36] = 0;
    assert_eq!(b.decision(&mut c), WAIT);
    assert_eq!(b.reg(NDTR), 36);
    accepted(&mut b, &mut c);
}

fn after_error(mut b: Board<'_>, c: Cpu) {
    assert_eq!(b.reg(UART + 8), 0);
    assert_eq!(b.reg(UART + 28) & 0x1f, 0);
    assert_eq!(b.reg(UART) & 16, 16);
    assert_eq!(b.io.select(false), None);
    let mut quiet = b.clone();
    let mut core = c.clone();
    quiet.input(RxEvent::Idle);
    assert_eq!(quiet.decision(&mut core), WAIT);
    cancel_in_gap(quiet, core);

    // A suffix of the damaged packet, or an entire clean packet after an isolated FE.
    for count in 1..=18 {
        let (mut board, mut cpu) = (b.clone(), c.clone());
        let frame = packet(2);
        let bytes = &frame[18 - count..];
        board.send_packet(bytes);
        assert_eq!(board.reg(NDTR), 36);
        assert_eq!(board.io.select(false), None);
        board.input(RxEvent::Idle);
        assert_eq!(
            board.decision(&mut cpu),
            if count == 18 { ERR + 8 } else { BAD }
        );
        assert_eq!(board.decision(&mut cpu), WAIT);
        let stale = count.min(17).saturating_sub(2);
        assert_eq!(board.reg(NDTR), 36 - stale as u32);
        if stale != 0 {
            assert_eq!(&board.sram[..stale], &bytes[2..2 + stale]);
            cancel_in_gap(board.clone(), cpu.clone());
            board.send_packet(&packet(3));
            board.input(RxEvent::Idle);
            assert_eq!(board.decision(&mut cpu), BAD + 18 + stale as u32);
            assert_eq!(&board.sram[stale..stale + 18], &packet(3));
            assert_eq!(board.decision(&mut cpu), WAIT);
        }
        accepted(&mut board, &mut cpu);
    }
}

fn after_idle(mut b: Board<'_>, mut c: Cpu) {
    assert_eq!(b.reg(NDTR), 18);
    assert_eq!(b.reg(UART + 28) & 16, 0);
    cancel_in_gap(b.clone(), c.clone());
    b.send_packet(&packet(2));
    assert_eq!(b.decision(&mut c), BAD + 36);
    assert_eq!(&b.sram[..18], &packet(1));
    assert_eq!(&b.sram[18..36], &packet(2));
    assert_eq!(b.decision(&mut c), WAIT);
    b.input(RxEvent::Idle);
    assert_eq!(b.decision(&mut c), BAD);
    assert_eq!(b.decision(&mut c), WAIT);
    accepted(&mut b, &mut c);
}

fn sweep(mut b: Board<'_>, mut c: Cpu, opt: &str) {
    for _ in 0..4096 {
        assert_eq!(b.step(&mut c), Ok(None));
        if b.checkpoint.take().is_some() {
            break;
        }
    }
    assert_eq!(b.reg(UART + 8), 65);
    assert_eq!(b.reg(UART) & 0x100, 0x100);
    assert_eq!(b.reg(0x4002_0814) & 127, 65);
    assert_eq!(b.reg(0x4002_0090), UART + 36);
    assert_eq!(b.reg(NDTR), 36);
    let mut lost = Vec::new();
    let mut merged = Vec::new();
    for offset in 0..4096 {
        if offset < 4 {
            println!("offset {offset} next PC {:#x}", c.pc());
        }
        for event in [RxEvent::Frame8E2(0x800), RxEvent::Idle] {
            let (mut fork, mut cpu) = (b.clone(), c.clone());
            fork.marker = None;
            if event == RxEvent::Idle {
                // The CPU is suspended for one entire packet and its idle interval.
                fork.send_packet(&packet(1));
            }
            fork.input(event);
            let result = fork.decision(&mut cpu);
            match (event, result) {
                (RxEvent::Idle, WAIT) => {
                    merged.push(offset);
                    after_idle(fork, cpu);
                }
                (RxEvent::Idle, GOOD) => assert_eq!(&fork.sram[..18], &packet(1)),
                (_, WAIT) => {
                    lost.push(offset);
                    after_error(fork, cpu);
                }
                _ => assert_eq!(result, ERR + 2, "offset {offset}"),
            }
        }
        if b.marker == Some(0x10000) {
            println!("{} boundaries FE {lost:?} IDLE {merged:?}", offset + 1);
            let last = if opt == "s" { 2 } else { 1 };
            assert_eq!(lost, (1..=last).collect::<Vec<_>>());
            assert_eq!(merged, (0..=last).collect::<Vec<_>>());
            return;
        }
        assert_eq!(b.step(&mut c), Ok(None));
    }
    panic!("no pending marker")
}
