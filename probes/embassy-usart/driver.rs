//! RM0468 Rev 3 Tables 7, 98, 140, 418. DS13313 Rev 5 §3.3 and Table 8.
use keel_thumb_interp::{Bus, Cpu, Fault};
use plimsoll::stm32h723::{Exception, Gpiod, Interrupts, RegisterError, RxEvent};
use std::collections::BTreeMap;

mod dbus;

const FLASH: u32 = 0x0800_0000;
const DTCM: u32 = 0x2000_0000;
const STACK_TOP: u32 = DTCM + 0x8000;
const MARKER: u32 = DTCM + 0x3f00;
const SRAM: u32 = 0x3000_0000;
const CR1: u32 = 0x4000_4800;
const CR3: u32 = 0x4000_4808;
const ISR: u32 = 0x4000_481c;
const ICR: u32 = 0x4000_4820;
const STREAM: u32 = 0x4002_0010;
const NDTR: u32 = 0x4002_0014;
const DMA: u16 = 11;
const TX_DMA: u16 = 12;
const USART: u16 = 39;
const FIRST: [u8; 4] = [0xa4, 0x61, 0x75, 0];
const NEXT: [u8; 4] = [0x8d, 0x12, 0x34, 0x96];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Case {
    Strict,
    Full,
    Idle(usize),
    Cancel(usize),
    Framing,
    Noise,
    Overrun,
    FailedWrite,
    BeforeCheck,
    AfterCheck,
    IdleDuringSetup,
    EarlyCompletion,
    Duplex,
    Dbus,
}

// Startup fixture only. The power and oscillator ready flags settle between transactions.
// No general register fallback. See RM0468 §§4.9, 6.8, 8.7, 12.4.26 and DBGMCU_CR.
fn startup() -> BTreeMap<u32, u32> {
    let mut regs = BTreeMap::from([
        (0x5c00_1004, 0),           // DBGMCU_CR
        (0x5800_0748, 0),           // SYSCFG_UR18
        (0x5200_2000, 0x37),        // FLASH_ACR
        (0x5802_4800, 0xf000_c000), // PWR_CR1
        (0x5802_4804, 0x6000),      // PWR_CSR1
        (0x5802_480c, 0x46),        // PWR_CR3
        (0x5802_4818, 0x6000),      // PWR_D3CR
        (0x5802_4400, 5),           // RCC_CR, HSI ready
        (0x5802_4428, 0x0202_0200), // PLLCKSELR
        (0x5802_442c, 0x01ff_0000), // PLLCFGR
    ]);
    for offset in [
        0x10, 0x18, 0x1c, 0x20, 0x4c, 0x50, 0x54, 0x58, 0x70, 0x90, 0x9c, 0xd4, 0xd8, 0xe0, 0xe8,
        0xec, 0xf4,
    ] {
        regs.insert(0x5802_4400 + offset, 0);
    }
    regs
}

#[derive(Clone)]
struct Board<'a> {
    flash: &'a [u8],
    dtcm: [u8; 0x8000],
    sram: Vec<u8>,
    clocks: BTreeMap<u32, u32>,
    port: Gpiod,
    io: Interrupts,
    case: Case,
    marker: Option<u32>,
    checkpoint: Option<Case>,
    reserved: u32,
    handlers: Vec<u16>,
}

fn range(addr: u32, base: u32, len: usize) -> Option<std::ops::Range<usize>> {
    let start = addr.checked_sub(base)? as usize;
    Some(start..start.checked_add(len)?)
}

fn word(bytes: &[u8]) -> u32 {
    u32::from_le_bytes(bytes.try_into().unwrap())
}

impl Bus for Board<'_> {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), Fault> {
        if let Some(data) = range(addr, FLASH, dst.len()).and_then(|r| self.flash.get(r)) {
            dst.copy_from_slice(data);
        } else if let Some(data) = range(addr, DTCM, dst.len()).and_then(|r| self.dtcm.get(r)) {
            dst.copy_from_slice(data);
        } else if let Some(data) = range(addr, SRAM, dst.len()).and_then(|r| self.sram.get(r)) {
            dst.copy_from_slice(data);
        } else if let Some(value) = self.clocks.get(&addr) {
            assert_eq!(dst.len(), 4);
            dst.copy_from_slice(&value.to_le_bytes());
        } else if (0x5802_0c00..0x5802_1000).contains(&addr) {
            self.port.read(addr, dst).unwrap();
        } else {
            self.io.read(addr, dst).map_err(|_| Fault::Read(addr))?;
            if addr == CR3 && word(dst) & 64 != 0 && self.io.active().is_none() {
                self.checkpoint = Some(Case::AfterCheck);
            }
        }
        Ok(())
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), Fault> {
        if let Some(data) = range(addr, DTCM, src.len()).and_then(|r| self.dtcm.get_mut(r)) {
            data.copy_from_slice(src);
            if addr == MARKER {
                self.marker = Some(word(src));
            }
        } else if let Some(slot) =
            range(addr, SRAM + 8, src.len()).and_then(|r| self.sram[8..12].get_mut(r))
        {
            assert_eq!(self.case, Case::Duplex);
            slot.copy_from_slice(src);
        } else if let Some(reg) = self.clocks.get_mut(&addr) {
            let value = word(src);
            *reg = match addr {
                0x5800_0748 | 0x5802_4804 => return Err(Fault::Write(addr)),
                0x5802_4818 => value | (1 << 13),
                0x5802_44e0 => {
                    self.port.write(addr, &(value & 8).to_le_bytes()).unwrap();
                    self.port.advance_ahb_clocks(2);
                    value
                }
                _ => value,
            };
        } else if (0x5802_0c00..0x5802_1000).contains(&addr) {
            self.port.write(addr, src).unwrap();
        } else if matches!(addr, ICR | 0x4000_5020) && word(src) & !0xff != 0 {
            // §53.8.11: ISR bits 31:21 are reserved in ICR. Preserve the strict
            // rejection separately. Subsequent experiments assume those writes have no effect.
            assert_eq!(self.io.write(addr, src), Err(RegisterError::Configuration));
            self.reserved |= word(src) & !0xff;
            let allowed = if self.case == Case::Duplex {
                0x0de0_0000 // Also TEACK.
            } else {
                0x0dc0_0000
            };
            assert_eq!(self.reserved & !allowed, 0);
            if self.case == Case::Strict {
                return Err(Fault::Write(addr));
            }
            self.io
                .write(addr, &(word(src) & 0xff).to_le_bytes())
                .unwrap();
        } else {
            self.io
                .write(addr, src)
                .unwrap_or_else(|e| panic!("{addr:#x} {src:02x?}: {e}"));
            if matches!(addr, CR3 | 0x4000_5008) && word(src) & 64 != 0 {
                self.checkpoint = Some(Case::BeforeCheck);
            }
        }
        Ok(())
    }
}

impl<'a> Board<'a> {
    fn boot(flash: &'a [u8], case: Case) -> (Self, Cpu) {
        let mut board = Self {
            flash,
            case,
            dtcm: [0; 0x8000],
            sram: vec![0xcc; if case == Case::Dbus { 37 } else { 17 }],
            clocks: startup(),
            port: Gpiod::default(),
            io: Interrupts::default(),
            marker: None,
            checkpoint: None,
            reserved: 0,
            handlers: Vec::new(),
        };
        board.sram[16] = u8::from(matches!(case, Case::Cancel(_)));
        board.io.write(0xe000_ed08, &FLASH.to_le_bytes()).unwrap();
        let mut cpu = Cpu::new(word(&flash[4..8])).unwrap();
        assert_eq!(word(&flash[..4]), STACK_TOP);
        cpu.set_sp(STACK_TOP).unwrap();
        (board, cpu)
    }

    fn reg(&mut self, addr: u32) -> u32 {
        let mut buf = [0; 4];
        self.read(addr, &mut buf).unwrap();
        word(&buf)
    }

    fn step(&mut self, cpu: &mut Cpu) -> Result<Option<u8>, Fault> {
        let mask = cpu.interrupts_masked();
        if let Some((source, slot)) = self.io.select(mask) {
            let Exception::External(irq @ (DMA | TX_DMA | 16 | USART | 53)) = source else {
                panic!("{source:?}")
            };
            let handler = self.reg(slot);
            assert!(cpu.preempt_irq(irq, handler, self)?);
            self.io.accept(source, mask).unwrap();
            assert_eq!(cpu.ipsr(), source.number());
            self.handlers.push(irq);
        }
        let pc = cpu.pc();
        let code = pc
            .checked_sub(FLASH)
            .and_then(|i| self.flash.get(i as usize..))
            .ok_or(Fault::Unmapped(pc))?;
        let stop = cpu.step_with_bus(code, self)?;
        if let Some(old) = self.io.active()
            && old.number() != cpu.ipsr()
        {
            self.io.complete(old).unwrap();
        }
        assert_eq!(cpu.ipsr(), self.io.active().map_or(0, Exception::number));
        Ok(stop)
    }

    fn configured(&mut self) {
        assert_eq!(self.reg(0x5802_4400) & 0x3d, 5); // 64 MHz HSI, DIV1
        assert_eq!(self.reg(0x5802_4410) & 7, 0);
        assert_eq!(self.reg(0x5802_4418) & 0xf0f, 0);
        assert_eq!(self.reg(0x5802_441c) & 0x70, 0);
        assert_eq!(self.reg(0x5802_4454) & 7, 0); // PCLK1
        assert_eq!(self.reg(0x5802_44d8) & 1, 1);
        assert_ne!(self.reg(0x5802_44e8) & (1 << 18), 0);
        assert_eq!(self.reg(0x5802_4490) & (1 << 18), 0);
        assert_eq!(self.reg(0x5802_0c00) >> 18 & 3, 2);
        assert_eq!(self.reg(0x5802_0c24) >> 4 & 15, 7); // PD9 AF7
        if self.case == Case::Duplex {
            assert_eq!(self.reg(0x5802_0c00) >> 16 & 3, 2);
            assert_eq!(self.reg(0x5802_0c24) & 15, 7); // PD8 AF7
            assert_eq!(self.reg(CR1), 0x2000_000d);
        } else {
            assert_eq!(self.reg(CR1), 0x2000_0005);
        }
        assert_eq!(self.reg(0x4000_480c), 64); // 1 Mbaud at 16x
        assert_eq!(self.reg(0x4000_482c), 0);
    }

    fn beat(&mut self) -> bool {
        let memory = &mut self.sram;
        self.io
            .grant_dma(
                |_| unreachable!("RX wins ties on stream 0"),
                |addr, b| {
                    let offset = addr.checked_sub(SRAM).unwrap() as usize;
                    assert!(matches!(offset,0..=3|8..=11));
                    if self.case == Case::FailedWrite && offset == 2 {
                        return false;
                    }
                    memory[offset] = b;
                    true
                },
            )
            .unwrap()
    }

    fn send(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.io.usart3_input(RxEvent::Byte(b)).unwrap();
            assert!(self.beat());
        }
    }

    fn stimulus(&mut self) {
        assert_eq!(self.reg(STREAM) & 0x0010_051d, 0x0010_0415);
        if self.case == Case::IdleDuringSetup {
            // The CPU resumed after a full idle gap, but no read has completed.
            assert_eq!(self.reg(NDTR), 3);
            assert_eq!(self.reg(ISR) & 0x10, 0);
            assert!(self.handlers.is_empty());
            self.send(&FIRST[1..2]);
            self.io.usart3_input(RxEvent::Idle).unwrap();
            return;
        }
        assert_eq!(self.reg(NDTR), 4);
        match self.case {
            Case::Full => self.send(&FIRST),
            Case::Idle(n) => {
                self.send(&FIRST[..n]);
                self.io.usart3_input(RxEvent::Idle).unwrap();
            }
            Case::Cancel(n) => self.send(&FIRST[..n]),
            Case::Framing | Case::Noise => {
                self.send(&FIRST[..1]);
                let error = if self.case == Case::Framing {
                    RxEvent::FramingError
                } else {
                    RxEvent::Noise
                };
                self.io.usart3_input(error).unwrap();
                assert!(!self.beat());
            }
            Case::Overrun => {
                for b in 1..=18 {
                    self.io.usart3_input(RxEvent::Byte(b)).unwrap();
                }
            }
            Case::FailedWrite => self.send(&FIRST[..3]),
            Case::AfterCheck => {
                assert_eq!(self.handlers, [USART]);
                assert_eq!(self.reg(CR3), 0);
                assert_eq!(self.reg(ISR) & 0x1e, 0);
            }
            _ => panic!("unexpected wait in {:?}", self.case),
        }
    }

    fn stopped(&mut self) {
        assert_eq!(self.reg(STREAM) & 1, 0);
        assert_eq!(self.reg(CR3) & 0x41, 0);
        assert_eq!(self.reg(0x4000_4800) & 0x30, 0);
        assert_eq!(self.io.select(false), None);
    }

    fn check_result(&mut self, outcome: u32) {
        let (bytes, result) = match self.case {
            Case::Full | Case::EarlyCompletion => (4, 4),
            Case::Idle(n) => (n, n as u32),
            Case::IdleDuringSetup => (2, 2),
            Case::Cancel(n) => (n, 10),
            Case::Framing => (1, 11),
            Case::BeforeCheck => (0, 11),
            Case::Noise => (1, 12),
            Case::Overrun => (0, 13),
            _ => panic!("unexpected result in {:?}", self.case),
        };
        assert_eq!(outcome, result);
        if matches!(
            self.case,
            Case::Full | Case::EarlyCompletion | Case::Cancel(_)
        ) {
            assert_eq!(self.handlers, [DMA]);
        } else {
            // A USART event wakes the task. Dropping the partial DMA sets TCIF0.
            assert_eq!(self.handlers, [USART, DMA]);
        }
        self.stopped();
        assert_eq!(self.reg(NDTR), 4 - bytes as u32);
        assert_eq!(&self.sram[..bytes], &FIRST[..bytes]);
        assert!(self.sram[bytes..16].iter().all(|&b| b == 0xcc));
        if matches!(self.case, Case::Cancel(_)) {
            self.io.usart3_input(RxEvent::Byte(0xdd)).unwrap();
            assert!(!self.beat());
        }
    }
}

fn observed_stack(cpu: &Cpu) -> u32 {
    let sp = cpu.registers()[13];
    assert!((DTCM + 0x4000..=STACK_TOP).contains(&sp));
    STACK_TOP - sp
}

fn check_stall(board: &mut Board<'_>) {
    assert_eq!(board.handlers, [USART]);
    assert_eq!(board.io.select(false), None);
    assert_eq!(board.reg(STREAM) & 1, 1);
    assert_eq!(board.reg(CR3), 0);
    assert_eq!(board.reg(ISR) & 0x3e, 0);
    // A full buffer's worth of subsequent clean traffic, with no idle gap.
    for b in NEXT {
        board.io.usart3_input(RxEvent::Byte(b)).unwrap();
        assert!(!board.beat());
    }
    assert_eq!(board.reg(NDTR), 4);
    assert_eq!(board.io.select(false), None);
    assert_eq!(board.reg(ISR) & 0x20, 0x20);
    assert_eq!(&board.sram[..16], &[0xcc; 16]);
}

// Fork the same execution after every instruction from enabling DMAR through
// the first Pending return. Each fork gets exactly one framing error.
fn sweep(flash: &[u8], fixed: bool, peak: &mut u32) {
    let (mut board, mut cpu) = Board::boot(flash, Case::Framing);
    if fixed {
        board.sram[16] = 2;
    }
    let mut armed = false;
    let mut count = 0;
    let mut stalls = Vec::new();
    for _ in 0..32_768 {
        assert_eq!(board.step(&mut cpu), Ok(None));
        if board.checkpoint.take() == Some(Case::BeforeCheck) {
            armed = true;
        }
        if !armed {
            board.marker = None;
            continue;
        }
        let mut fork = board.clone();
        let mut core = cpu.clone();
        fork.marker = None;
        fork.io.usart3_input(RxEvent::FramingError).unwrap();
        let mut observed = false;
        for _ in 0..4096 {
            assert_eq!(fork.step(&mut core), Ok(None));
            *peak = (*peak).max(observed_stack(&core));
            match fork.marker.take() {
                None | Some(0x10000) => continue,
                Some(0x2000b) => {
                    assert_eq!(fork.handlers.first(), Some(&USART));
                    fork.stopped();
                }
                Some(0x630000) => {
                    check_stall(&mut fork);
                    stalls.push(count);
                }
                Some(other) => panic!("unexpected event {other:#x} at offset {count}"),
            }
            observed = true;
            break;
        }
        assert!(observed, "no result after injection at offset {count}");
        count += 1;
        if board.marker == Some(0x10000) {
            let method = if fixed { "read" } else { "read_until_idle" };
            println!("{method} framing error at {count} boundaries, stalled offsets {stalls:?}");
            assert!(count > 0 && stalls.len() < count);
            assert_eq!(stalls.is_empty(), fixed);
            return;
        }
    }
    panic!("did not reach the first waiting task")
}

fn replay(flash: &[u8], case: Case) -> u32 {
    let (mut board, mut cpu) = Board::boot(flash, case);
    let mut peak = 0;
    let mut second = false;
    let mut injected = false;
    let mut waits = 0;
    let mut saved = [0; 8];
    for _ in 0..32_768 {
        let result = board.step(&mut cpu);
        peak = peak.max(observed_stack(&cpu));
        if case == Case::Strict && result == Err(Fault::Write(ICR)) {
            assert_ne!(board.reserved & (1 << 22), 0);
            println!("strict ICR rejected reserved bits {:#010x}", board.reserved);
            return peak;
        }
        let stop = result.unwrap_or_else(|e| panic!("{case:?}, PC {:#x}: {e}", cpu.pc()));
        if let Some(reason) = stop {
            if case == Case::FailedWrite {
                assert_eq!(reason, 255);
                assert_eq!(cpu.ipsr(), 27);
                assert_eq!(board.handlers, [DMA]);
                assert_ne!(board.reg(0x4002_0000) & 8, 0);
                assert_eq!(&board.sram[..4], &[0xa4, 0x61, 0xcc, 0xcc]);
                return peak;
            }
            assert_eq!(reason, 42, "{case:?}, handlers {:?}", board.handlers);
            assert!(second);
            assert_eq!(cpu.ipsr(), 0);
            assert!(!cpu.interrupts_masked());
            board.stopped();
            assert_eq!(board.reg(NDTR), 0);
            assert_eq!(&board.sram[..8], &saved);
            assert_eq!(&board.sram[12..16], &[0xcc; 4]);
            if case == Case::Overrun {
                assert_eq!(&board.sram[8..12], &[3, 4, 5, 6]);
            } else {
                assert_eq!(&board.sram[8..12], &NEXT);
            }
            assert_eq!(board.handlers.pop(), Some(DMA));
            assert_eq!(board.handlers.last(), Some(&DMA));
            return peak;
        }
        if let Some(boundary) = board.checkpoint.take() {
            if !second && !injected {
                if case == boundary {
                    board.io.usart3_input(RxEvent::FramingError).unwrap();
                    injected = true;
                } else if case == Case::IdleDuringSetup && boundary == Case::AfterCheck {
                    board.send(&FIRST[..1]);
                    board.io.usart3_input(RxEvent::Idle).unwrap();
                    assert_ne!(board.reg(ISR) & 0x10, 0);
                    injected = true;
                } else if case == Case::EarlyCompletion {
                    board.send(&FIRST);
                    injected = true;
                }
            } else if second && case == Case::Overrun && boundary == Case::BeforeCheck {
                while board.beat() {}
            }
        }
        if let Some(marker) = board.marker.take() {
            assert_eq!(cpu.ipsr(), 0);
            match marker >> 16 {
                0 => board.configured(),
                1 => {
                    waits += 1;
                    assert!(waits <= 2);
                    if second {
                        board.send(&NEXT);
                    } else {
                        board.stimulus();
                    }
                }
                2 => {
                    assert!(!second);
                    board.check_result(marker & 0xffff);
                    saved.copy_from_slice(&board.sram[..8]);
                    second = true;
                }
                99 => {
                    assert_eq!(case, Case::AfterCheck);
                    assert!(injected && !second);
                    check_stall(&mut board);
                    return peak;
                }
                _ => panic!("unexpected marker {marker}"),
            }
        }
    }
    panic!("{case:?} exceeded instruction limit at {:#x}", cpu.pc())
}

#[test]
fn embassy_usart_and_dma() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("usart-{opt}.bin")).unwrap();
        assert!(flash.len() <= 1024 * 1024);
        let mut peak = 0;
        for case in [
            Case::Strict,
            Case::Full,
            Case::Idle(1),
            Case::Idle(2),
            Case::Idle(3),
            Case::Cancel(0),
            Case::Cancel(1),
            Case::Cancel(2),
            Case::Cancel(3),
            Case::Cancel(4),
            Case::Framing,
            Case::Noise,
            Case::FailedWrite,
            Case::Overrun,
            Case::BeforeCheck,
            Case::AfterCheck,
            Case::IdleDuringSetup,
            Case::EarlyCompletion,
        ] {
            peak = peak.max(replay(&flash, case));
            if matches!(
                case,
                Case::FailedWrite | Case::Overrun | Case::AfterCheck | Case::IdleDuringSetup
            ) {
                println!("opt={opt} reproduced {case:?}");
            }
        }
        sweep(&flash, false, &mut peak);
        sweep(&flash, true, &mut peak);
        println!(
            "opt={opt} flash={} BSS={} max observed stack={peak} bytes",
            flash.len(),
            word(&flash[1020..1024])
        );
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Schedule {
    RxFirst,
    TxFirst,
    CancelRead,
    CancelFlush,
    FixedRxFirst,
    FixedTxFirst,
    LateFlushWake,
}

impl Board<'_> {
    // Each stage ends at a guest marker or the final success breakpoint.
    fn expect_stage(&mut self, cpu: &mut Cpu, expected: Option<u32>) {
        for _ in 0..4096 {
            let stop = self
                .step(cpu)
                .unwrap_or_else(|e| panic!("PC {:#x}: {e}", cpu.pc()));
            observed_stack(cpu);
            if let Some(reason) = stop {
                assert_eq!(reason, 42, "expected {expected:?} at {:#x}", cpu.pc());
                assert_eq!(expected, None);
                assert_eq!(cpu.ipsr(), 0);
                return;
            }
            if let Some(marker) = self.marker.take() {
                assert_eq!(cpu.ipsr(), 0);
                assert_eq!(Some(marker), expected, "handlers {:?}", self.handlers);
                return;
            }
        }
        panic!("waiting for {expected:?} at {:#x}", cpu.pc());
    }

    fn check_tx(&mut self, bytes: &[u8], samples: std::ops::Range<usize>) {
        for sample in samples {
            let frame = (u16::from(bytes[sample / 160]) << 1) | 0x200;
            let high = frame & (1 << (sample / 16 % 10)) != 0;
            assert_eq!(self.io.usart3_tx_high(), Some(high), "TX sample {sample}");
            self.io.advance_usart3_tx(1).unwrap();
        }
    }

    fn check_rx_prefix(&self, n: usize) {
        assert_eq!(&self.sram[..n], &FIRST[..n]);
        assert!(self.sram[n..8].iter().all(|&b| b == 0xcc));
    }

    fn check_reuse(&mut self, cpu: &mut Cpu, n: usize) {
        self.expect_stage(cpu, Some(0x60000));
        self.stopped();
        self.check_rx_prefix(n);
        assert_eq!(self.reg(CR1) & 0x40, 0);
        assert!(self.sram[8..16].iter().all(|&b| b == 0xcc));
        self.expect_stage(cpu, Some(0x10000));
        self.send(&NEXT);
        self.expect_stage(cpu, Some(0x10000));
        self.check_tx(&[0xc3], 0..160);
        self.expect_stage(cpu, None);
        self.stopped();
        self.check_rx_prefix(n);
        assert_eq!(&self.sram[8..12], &NEXT);
        assert_eq!(&self.sram[12..16], &[0xcc; 4]);
        assert_eq!(self.reg(CR1) & 0x40, 0);
        assert_eq!(self.reg(ISR) & 0x40, 0x40);
    }
}

fn concurrent(flash: &[u8], schedule: Schedule) -> (Board<'_>, Cpu) {
    let (mut board, mut cpu) = Board::boot(flash, Case::Duplex);
    board.sram[16] = schedule as u8;
    board.expect_stage(&mut cpu, Some(0));
    board.configured();
    board.expect_stage(&mut cpu, Some(0x30000));
    let fixed = matches!(schedule, Schedule::FixedRxFirst | Schedule::FixedTxFirst);
    assert_eq!(board.reg(CR1) & 0x50, if fixed { 0x40 } else { 0x50 });
    assert_eq!(board.reg(CR3) & 0x41, 0x41);
    assert_eq!(board.reg(NDTR), 4);
    assert_eq!(board.reg(ISR) & 0x0080_0040, 0);
    assert!(board.handlers.is_empty());
    (board, cpu)
}

const TX: [u8; 2] = [0x56, 0xa7];

#[test]
fn polling_a_short_dma_read_first_can_swallow_the_flush_wake_in_embassy_0_6_0() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("duplex-{opt}.bin")).unwrap();
        for schedule in [
            Schedule::RxFirst,
            Schedule::TxFirst,
            Schedule::FixedRxFirst,
            Schedule::FixedTxFirst,
        ] {
            let (mut board, mut cpu) = concurrent(&flash, schedule);
            let fixed = matches!(schedule, Schedule::FixedRxFirst | Schedule::FixedTxFirst);
            board.send(&FIRST[..1]);
            board.check_tx(&TX, 0..320);
            if !fixed {
                board.io.usart3_input(RxEvent::Idle).unwrap();
            }
            board.expect_stage(&mut cpu, Some(0x70000));
            assert_eq!(board.reg(ISR) & 0x50, if fixed { 0x40 } else { 0x50 });
            assert_eq!(board.reg(CR1) & 0x50, 0);
            assert!(board.handlers.contains(&USART));
            board.expect_stage(&mut cpu, Some(0x80000));
            assert_eq!(board.reg(ISR) & 0x50, 0);
            if matches!(schedule, Schedule::RxFirst | Schedule::FixedRxFirst) {
                board.expect_stage(&mut cpu, Some(0x630001));
                if fixed {
                    assert_eq!(board.reg(NDTR), 3);
                    assert_eq!(board.reg(STREAM) & 1, 1);
                    assert_eq!(board.io.select(false), None);
                } else {
                    board.stopped();
                }
                assert_eq!(board.reg(CR1) & 0x40, 0);
                board.check_rx_prefix(1);
            } else {
                if fixed {
                    board.expect_stage(&mut cpu, Some(0x90000));
                    board.send(&FIRST[1..]);
                }
                board.check_reuse(&mut cpu, if fixed { 4 } else { 1 });
            }
        }
        println!("opt={opt} read and read_until_idle lost TC only with RX polled first");
    }
}

#[test]
fn both_halves_restart_after_staged_cancellation_at_each_transmit_sample() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("duplex-{opt}.bin")).unwrap();
        for schedule in [Schedule::CancelRead, Schedule::CancelFlush] {
            let (start, core) = concurrent(&flash, schedule);
            let mut tested = 0;
            for n in 0..=FIRST.len() {
                for sample in 0..=320 {
                    let mut board = start.clone();
                    let mut cpu = core.clone();
                    board.send(&FIRST[..n]);
                    board.check_tx(&TX, 0..sample);
                    board.expect_stage(&mut cpu, Some(0x40000));
                    board.check_rx_prefix(n);
                    assert_eq!(board.reg(NDTR), 4 - n as u32);
                    if schedule == Schedule::CancelRead {
                        board.stopped();
                        board.io.usart3_input(RxEvent::Byte(0xdd)).unwrap();
                        assert!(!board.beat());
                        board.check_tx(&TX, sample..320);
                        board.check_reuse(&mut cpu, n);
                    } else {
                        // A new flush waits for the original bytes unless TC already arrived.
                        if sample < 320 {
                            board.expect_stage(&mut cpu, Some(0x10000));
                            board.check_tx(&TX, sample..320);
                        }
                        board.expect_stage(&mut cpu, Some(0x50000));
                        assert_eq!(board.reg(ISR) & 0x40, 0x40);
                        board.send(&FIRST[n..]);
                        board.check_reuse(&mut cpu, 4);
                    }
                    tested += 1;
                }
            }
            println!("opt={opt} {schedule:?} completed {tested} schedules");
        }
    }
}

// One peripheral event delivered between two instructions of a future's cleanup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Arrival {
    TxComplete,
    Byte,
    ByteThenIdle,
}

fn finish_after_cleanup(mut board: Board<'_>, mut cpu: Cpu, schedule: Schedule, arrival: Arrival) {
    let mut sent = 0;
    match arrival {
        Arrival::TxComplete => board.check_tx(&TX, 0..320),
        Arrival::Byte | Arrival::ByteThenIdle => {
            board.io.usart3_input(RxEvent::Byte(FIRST[0])).unwrap();
            board.beat();
            if arrival == Arrival::ByteThenIdle {
                board.io.usart3_input(RxEvent::Idle).unwrap();
            }
            sent = 1;
        }
    }
    board.expect_stage(&mut cpu, Some(0x40000));
    let received = 4 - board.reg(NDTR) as usize;
    assert!(received <= sent);
    if schedule == Schedule::CancelRead {
        // A byte that missed the DMA transfer stays in the FIFO, never in the released buffer.
        assert_eq!(board.reg(ISR) & 0x20 != 0, received < sent);
        board.stopped();
        if arrival != Arrival::TxComplete {
            board.check_tx(&TX, 0..320);
        }
        board.check_reuse(&mut cpu, received);
    } else {
        assert_eq!(received, sent);
        if arrival != Arrival::TxComplete {
            board.expect_stage(&mut cpu, Some(0x10000));
            board.check_tx(&TX, 0..320);
        }
        board.expect_stage(&mut cpu, Some(0x50000));
        board.send(&FIRST[sent..]);
        board.check_reuse(&mut cpu, 4);
    }
}

#[test]
fn an_arrival_at_any_instruction_of_a_cancelled_future_leaves_both_halves_usable() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("duplex-{opt}.bin")).unwrap();
        for (schedule, arrivals) in [
            (
                Schedule::CancelRead,
                &[Arrival::TxComplete, Arrival::Byte, Arrival::ByteThenIdle][..],
            ),
            // An idle gap would complete the surviving read early.
            (Schedule::CancelFlush, &[Arrival::TxComplete, Arrival::Byte]),
        ] {
            let (mut board, mut cpu) = concurrent(&flash, schedule);
            let mut boundaries = 0;
            while board.marker.is_none() {
                for &arrival in arrivals {
                    finish_after_cleanup(board.clone(), cpu.clone(), schedule, arrival);
                }
                assert_eq!(board.step(&mut cpu), Ok(None));
                boundaries += 1;
                assert!(boundaries < 4096);
            }
            assert_eq!(board.marker, Some(0x40000));
            println!("opt={opt} {schedule:?} {arrivals:?} at {boundaries} boundaries");
        }
    }
}

#[test]
fn a_cancelled_flush_leaves_its_interrupt_armed_and_wakes_the_task_once() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("duplex-{opt}.bin")).unwrap();
        let (mut board, mut cpu) = concurrent(&flash, Schedule::LateFlushWake);
        board.expect_stage(&mut cpu, Some(0x40000));
        assert_eq!(board.reg(CR1) & 0x40, 0x40);
        assert!(board.handlers.is_empty());
        board.check_tx(&TX, 0..320);
        // The guest requires the wake. A new flush then finds TC set and never waits.
        board.expect_stage(&mut cpu, Some(0x50000));
        assert_eq!(board.handlers, [USART]);
        assert_eq!(board.reg(CR1) & 0x40, 0);
        board.send(&FIRST);
        board.check_reuse(&mut cpu, 4);
    }
}

const OUT: [u8; 4] = [0x56, 0xa7, 0x21, 0x83];
const TX_CR: u32 = 0x4002_0028;

fn start_pair(flash: &[u8], order: u8, fixed: bool) -> (Board<'_>, Cpu) {
    let (mut board, mut cpu) = Board::boot(flash, Case::Duplex);
    board.sram[16] = 2 * order + u8::from(fixed);
    board.expect_stage(&mut cpu, Some(0));
    board.configured();
    board.expect_stage(&mut cpu, Some(0xa0000));
    assert_eq!(board.reg(CR3) & 0xc0, 0xc0);
    assert_eq!(board.reg(NDTR), 4);
    assert_eq!(board.reg(TX_CR + 4), 4);
    assert_eq!(board.reg(TX_CR + 12), SRAM + 8);
    assert!(board.handlers.is_empty());
    (board, cpu)
}

impl Board<'_> {
    fn tx_beat(&mut self, index: usize, fail: bool) -> bool {
        let mut accessed = false;
        let granted = self
            .io
            .grant_dma(
                |a| {
                    assert_eq!(a, SRAM + 8 + index as u32);
                    accessed = true;
                    (!fail).then_some(self.sram[8 + index])
                },
                |_, _| unreachable!(),
            )
            .unwrap();
        assert_eq!(granted, accessed);
        granted
    }

    fn finish_rx(&mut self, fixed: bool, from: usize) {
        self.send(&FIRST[from..if fixed { 4 } else { 2 }]);
        if !fixed {
            self.io.usart3_input(RxEvent::Idle).unwrap();
        }
    }

    fn flush_pair(&mut self, cpu: &mut Cpu, bytes: &[u8]) {
        self.expect_stage(cpu, Some(0x10000));
        assert_eq!(self.reg(TX_CR) & 1, 0);
        assert_eq!(self.reg(CR1) & 64, 64);
        assert_eq!(self.reg(ISR) & 64, 0);
        self.check_tx(bytes, 0..160 * bytes.len());
        assert_eq!(self.reg(ISR) & 64, 64);
    }

    fn finish_pair(&mut self, cpu: &mut Cpu, n: usize, source: &[u8; 4]) {
        self.expect_stage(cpu, None);
        self.stopped();
        self.check_rx_prefix(n);
        assert_eq!(&self.sram[8..12], source);
        assert_eq!(&self.sram[12..16], &[0xcc; 4]);
        assert_eq!(self.reg(TX_CR) & 1, 0);
    }
}

#[test]
fn dma_write_and_read_finish_in_either_order_or_with_both_irqs_pending() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("tx-dma-{opt}.bin")).unwrap();
        for fixed in [false, true] {
            for order in 0..=2 {
                let (mut board, mut cpu) = start_pair(&flash, order, fixed);
                board.send(&FIRST[..1]);
                assert!(board.tx_beat(0, false));
                if order == 0 {
                    board.finish_rx(fixed, 1);
                    board.expect_stage(&mut cpu, Some(0xb0000));
                }
                for i in 1..4 {
                    assert!(board.tx_beat(i, false));
                }
                if order == 2 {
                    board.send(&FIRST[1..]);
                    assert_eq!(board.reg(0xe000_e200) & 0x1800, 0x1800);
                }
                board.flush_pair(&mut cpu, &OUT);
                if order == 2 {
                    assert_eq!(board.handlers, [DMA, TX_DMA]);
                }
                if order == 1 {
                    board.expect_stage(&mut cpu, Some(0xd0000));
                    board.finish_rx(fixed, 1);
                }
                board.finish_pair(&mut cpu, if fixed || order == 2 { 4 } else { 2 }, &OUT);
            }
        }
    }
}

fn restart_write(mut board: Board<'_>, mut cpu: Cpu, fixed: bool, n: usize) {
    board.expect_stage(&mut cpu, Some(0xc0000));
    assert_eq!(board.reg(TX_CR) & 1, 0);
    assert!(!board.tx_beat(n, false));
    board.expect_stage(&mut cpu, Some(0x10000));
    for i in 0..4 {
        assert!(board.tx_beat(i, false));
    }
    board.flush_pair(&mut cpu, &[&OUT[..n], &NEXT].concat());
    board.expect_stage(&mut cpu, Some(0xd0000));
    board.finish_rx(fixed, 1);
    board.finish_pair(&mut cpu, if fixed { 4 } else { 2 }, &NEXT);
}

#[test]
fn dropping_write_at_every_byte_and_granting_during_cleanup_preserves_the_wire_prefix() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("tx-dma-{opt}.bin")).unwrap();
        for fixed in [false, true] {
            let (start, cpu) = start_pair(&flash, 3, fixed);
            let mut boundaries = 0;
            for n in 0..=4 {
                let (mut board, mut cpu) = (start.clone(), cpu.clone());
                board.send(&FIRST[..1]);
                for i in 0..n {
                    assert!(board.tx_beat(i, false));
                }
                restart_write(board.clone(), cpu.clone(), fixed, n);
                let mut steps = 0;
                while board.marker.is_none() {
                    let mut branch = board.clone();
                    let enabled = branch.reg(TX_CR) & 1 != 0;
                    let extra = branch.tx_beat(n, false);
                    assert_eq!(extra, enabled);
                    restart_write(branch, cpu.clone(), fixed, n + usize::from(extra));
                    assert_eq!(board.step(&mut cpu), Ok(None));
                    steps += 1;
                    assert!(steps < 4096);
                }
                assert_eq!(board.marker, Some(0xc0000));
                boundaries += steps;
            }
            println!("opt={opt} fixed={fixed} TX cleanup grants at {boundaries} boundaries");
        }
    }
}

#[test]
fn a_failed_tx_read_panics_in_stream_one_without_transmitting_the_failed_byte() {
    for opt in ["s", "3"] {
        let flash = std::fs::read(format!("tx-dma-{opt}.bin")).unwrap();
        for fixed in [false, true] {
            let (mut board, mut cpu) = start_pair(&flash, 1, fixed);
            board.send(&FIRST[..1]);
            for i in 0..3 {
                assert!(board.tx_beat(i, i == 2));
            }
            assert_eq!(board.reg(0x4002_0000) & 0xf40, 0x600);
            assert_eq!(board.reg(TX_CR) & 1, 0);
            let stop = (0..4096).find_map(|_| board.step(&mut cpu).unwrap());
            assert_eq!(stop, Some(255));
            assert_eq!(cpu.ipsr(), 28);
            board.check_tx(&OUT[..2], 0..320);
            assert_eq!(board.reg(ISR) & 64, 64);
            board.check_rx_prefix(1);
            assert_eq!(board.reg(NDTR), 3);
        }
    }
}
