//! RM0468 Rev 3 Tables 7, 140. DS13313 Rev 5 §3.3 and Table 8.
use keel_thumb_interp::{Bus, Cpu, Fault};
use plimsoll::stm32h723::{CanFrame, CanLevel, Exception, Gpiod, Interrupts};
use std::collections::BTreeMap;

const FLASH: u32 = 0x0800_0000;
const DTCM: u32 = 0x2000_0000;
const STACK_TOP: u32 = DTCM + 0x8000;
const MARKER: u32 = DTCM + 0x3f00;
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
        0x38, 0x3c, 0x94, 0x10, 0x18, 0x1c, 0x20, 0x4c, 0x50, 0x54, 0x58, 0x70, 0x90, 0x9c, 0xd4,
        0xd8, 0xe0, 0xe8, 0xec, 0xf4,
    ] {
        regs.insert(0x5802_4400 + offset, 0);
    }
    regs
}

#[derive(Clone)]
struct Board<'a> {
    flash: &'a [u8],
    dtcm: [u8; 0x8000],
    clocks: BTreeMap<u32, u32>,
    port: Gpiod,
    io: Interrupts,
    marker: Option<u32>,
    started: bool,
    handlers: usize,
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
        if dst.len() == 8 && (0x4000_ac00..=0x4000_d3f8).contains(&addr) {
            self.read(addr, &mut dst[..4])?;
            return self.read(addr + 4, &mut dst[4..]);
        }
        if let Some(data) = range(addr, FLASH, dst.len()).and_then(|r| self.flash.get(r)) {
            dst.copy_from_slice(data);
        } else if let Some(data) = range(addr, DTCM, dst.len()).and_then(|r| self.dtcm.get(r)) {
            dst.copy_from_slice(data);
        } else if let Some(value) = self.clocks.get(&addr) {
            assert_eq!(dst.len(), 4);
            dst.copy_from_slice(&value.to_le_bytes());
        } else if (0x5802_0c00..0x5802_1000).contains(&addr) {
            self.port.read(addr, dst).unwrap();
        } else {
            self.io
                .read(addr, dst)
                .unwrap_or_else(|e| panic!("read {addr:#x} {} {e}", dst.len()));
        }
        Ok(())
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), Fault> {
        // Keel presents a doubleword transfer as one transaction. Split at the RAM bus.
        if src.len() == 8 && (0x4000_ac00..=0x4000_d3f8).contains(&addr) {
            self.write(addr, &src[..4])?;
            return self.write(addr + 4, &src[4..]);
        }
        if let Some(data) = range(addr, DTCM, src.len()).and_then(|r| self.dtcm.get_mut(r)) {
            data.copy_from_slice(src);
            if addr == MARKER {
                self.marker = Some(word(src));
            }
        } else if let Some(reg) = self.clocks.get_mut(&addr) {
            let value = word(src);
            *reg = match addr {
                0x5800_0748 | 0x5802_4804 => return Err(Fault::Write(addr)),
                0x5802_4400 => value | ((value & 0x1501_0000) << 1),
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
        } else {
            self.io
                .write(addr, src)
                .unwrap_or_else(|e| panic!("write {addr:#x} {src:02x?} {e}"));
            if addr == 0x4000_a018 && word(src) & 1 == 0 {
                self.started = true;
                self.io.fdcan1_bits(CanLevel::Recessive, 11).unwrap();
            }
        }
        Ok(())
    }
}

impl<'a> Board<'a> {
    fn boot(flash: &'a [u8]) -> (Self, Cpu) {
        let mut board = Self {
            flash,
            dtcm: [0; 0x8000],
            clocks: startup(),
            port: Gpiod::default(),
            io: Interrupts::default(),
            marker: None,
            started: false,
            handlers: 0,
        };
        let start = (word(&flash[0x3f4..0x3f8]) - FLASH) as usize;
        let len = word(&flash[0x3f8..0x3fc]) as usize;
        assert_eq!(start + len, flash.len());
        board.dtcm[..len].copy_from_slice(&flash[start..start + len]);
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
            let Exception::External(irq @ (19 | 21)) = source else {
                panic!("{source:?}")
            };
            let handler = self.reg(slot);
            assert!(cpu.preempt_irq(irq, handler, self)?);
            self.io.accept(source, mask).unwrap();
            assert_eq!(cpu.ipsr(), source.number());
            self.handlers += 1;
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

    fn tick(&mut self, cpu: &mut Cpu) -> Option<u8> {
        self.step(cpu)
            .unwrap_or_else(|e| panic!("pc {:#x} {e:?}", cpu.pc()))
    }

    fn until(&mut self, cpu: &mut Cpu) -> u32 {
        for _ in 0..65536 {
            if let Some(stop) = self.tick(cpu) {
                if stop == 255 {
                    let line = self.reg(MARKER + 8);
                    let file = (self.reg(MARKER + 12) - FLASH) as usize;
                    let len = self.reg(MARKER + 16) as usize;
                    panic!(
                        "guest panic at {}:{line}",
                        std::str::from_utf8(&self.flash[file..file + len]).unwrap()
                    );
                }
                assert_eq!(stop, 42);
                return 42;
            }
            if let Some(marker) = self.marker.take() {
                return marker >> 16;
            }
        }
        panic!("budget at {:#x}", cpu.pc())
    }

    fn input(&mut self, i: u8) {
        let frame = CanFrame {
            id: 0x50,
            data: vec![i, 0x5a],
            fd: false,
            brs: false,
        };
        assert_eq!(self.io.fdcan1_arbitrate(Some(&frame)).unwrap(), None);
    }

    fn service(&mut self, cpu: &mut Cpu) {
        for _ in 0..16384 {
            if self.io.active().is_none() && self.io.select(cpu.interrupts_masked()).is_none() {
                return;
            }
            assert_eq!(self.tick(cpu), None);
        }
        panic!("handler budget")
    }
}

// Inject exactly one frame after every instruction from INIT clear to buffered setup.
fn setup(flash: &[u8]) -> (Board<'_>, Cpu) {
    let (mut board, mut cpu) = Board::boot(flash);
    let mut boundaries = 0;
    let mut stalled = 0;
    for _ in 0..65536 {
        assert_eq!(board.tick(&mut cpu), None);
        if board.marker.take() == Some(0) {
            assert!(stalled > 0 && stalled < boundaries);
            println!("setup: {stalled} stalls in {boundaries} boundaries");
            assert_eq!(board.reg(0x5802_4450) >> 28 & 3, 2);
            assert_eq!(board.reg(0x5802_44ec) & 256, 256);
            assert_eq!(board.reg(0x5802_0c20) & 255, 0x99);
            assert_eq!(board.reg(0x4000_a01c), 0x2600_3a13);
            assert_eq!(board.reg(0x4000_a054), 0x0200_0211);
            return (board, cpu);
        }
        if !board.started {
            continue;
        }
        let (mut b, mut c) = (board.clone(), cpu.clone());
        b.input(1);
        assert_eq!(b.until(&mut c), 0);
        assert_eq!(b.until(&mut c), 1);
        match b.reg(0x4000_a0a4) & 127 {
            1 => {
                assert_eq!(b.handlers, 1);
                assert_eq!(b.reg(0x4000_a050) & 1, 0);
                assert_eq!(b.io.select(false), None);
                // Without a second arrival there is no wake. Replay from the same
                // Pending marker with another frame to check both are still delivered.
                assert_eq!(b.clone().until(&mut c.clone()), 99);
                stalled += 1;
            }
            0 => {}
            _ => panic!("unexpected fill"),
        }
        b.input(2);
        assert_eq!(b.until(&mut c), 42);
        boundaries += 1;
    }
    panic!("setup budget")
}

fn receive_sweep(mut b: Board<'_>, mut cpu: Cpu) {
    assert_eq!(b.until(&mut cpu), 1);
    b.input(1);
    for i in 0..16384 {
        let (mut copy, mut c) = (b.clone(), cpu.clone());
        copy.input(2);
        assert_eq!(copy.until(&mut c), 42);
        assert_eq!(copy.reg(0x4000_a0a4) & 127, 0);
        if b.handlers > 0 && b.io.active().is_none() {
            println!("RX handler: {} boundaries", i + 1);
            return;
        }
        assert_eq!(b.tick(&mut cpu), None);
    }
    panic!("RX handler budget")
}

fn traffic(mut b: Board<'_>, mut cpu: Cpu, recover: bool) {
    b.dtcm[0x3f04] = 1;
    // Drop a pending receive, then fill three hardware and eight software slots.
    assert_eq!(b.until(&mut cpu), 1);
    assert_eq!(b.until(&mut cpu), 1);
    assert_eq!(b.reg(0x4000_a0cc), 7);
    // Drop send 12. Its replacement cannot complete before a real TX wake.
    assert_eq!(b.until(&mut cpu), 1);
    b.input(1);
    b.service(&mut cpu);
    assert_eq!(b.reg(0x4000_a0cc), 7);
    if recover {
        for _ in 0..32 {
            b.io.fdcan1_tx_bit_error().unwrap();
        }
        b.service(&mut cpu);
        assert_eq!(b.reg(0x4000_a018), 1);
        assert_eq!(b.reg(0x4000_a044) & 128, 128);
        assert_eq!(b.reg(0x4000_a050) & (1 << 25), 0);
        // The external supervisor releases INIT without flushing either queue.
        b.io.write(0x4000_a018, &0u32.to_le_bytes()).unwrap();
        b.io.fdcan1_bits(CanLevel::Recessive, 1419).unwrap();
        b.service(&mut cpu);
        assert_eq!(b.io.fdcan1_arbitrate(None).unwrap(), None);
        b.io.fdcan1_bits(CanLevel::Recessive, 1).unwrap();
    }
    for i in (1u8..=11).chain([13]) {
        let sent = b.io.fdcan1_arbitrate(None).unwrap().unwrap();
        assert_eq!(
            sent,
            CanFrame {
                id: 0x300 - u16::from(i),
                data: vec![i, 0xa5],
                fd: false,
                brs: false
            }
        );
        b.service(&mut cpu);
        if i == 1 {
            assert_eq!(b.until(&mut cpu), 2);
        }
    }
    assert_eq!(b.io.fdcan1_arbitrate(None).unwrap(), None);
    assert_eq!(b.reg(0x4000_a0cc), 0);
    assert_eq!(b.until(&mut cpu), 1);
    b.input(2);
    assert_eq!(b.until(&mut cpu), 42);
    assert_eq!(b.reg(0x4000_a0cc), 0);
}

fn overflow(mut b: Board<'_>, mut cpu: Cpu) {
    b.dtcm[0x3f04] = 2;
    // Withhold interrupts for four arrivals. The fourth cannot overwrite the first.
    for i in [1, 2, 3, 99] {
        b.input(i);
    }
    assert_eq!(b.reg(0x4000_a0a4), 0x0300_0003);
    b.service(&mut cpu);
    assert_eq!(b.reg(0x4000_a0a4), 0x0200_0000);
    b.io.write(0x4000_a050, &8u32.to_le_bytes()).unwrap();
    // Keep servicing interrupts with the reader suspended. Frame 17 has no channel slot.
    for i in 4..=17 {
        b.input(i);
        b.service(&mut cpu);
    }
    assert_eq!(b.reg(0x4000_a0a4) & 0x0200_007f, 0);
    assert_eq!(b.until(&mut cpu), 1);
    b.input(18);
    assert_eq!(b.until(&mut cpu), 42);
}

fn fd_echo(flash: &[u8]) {
    let (mut b, mut cpu) = Board::boot(flash);
    b.dtcm[0x3f14] = 1;
    assert_eq!(b.until(&mut cpu), 1);
    assert_eq!(b.reg(0x4000_a018), 0x300);
    assert_eq!(b.reg(0x4000_a00c), 0xc11);
    let frame = CanFrame {
        id: 0x345,
        data: (0..64).collect(),
        fd: true,
        brs: true,
    };
    assert_eq!(b.io.fdcan1_arbitrate(Some(&frame)).unwrap(), None);
    assert_eq!(b.until(&mut cpu), 2);
    assert_eq!(b.io.fdcan1_arbitrate(None).unwrap(), Some(frame));
    assert_eq!(b.until(&mut cpu), 42);
}

#[test]
fn buffered_can() {
    for (opt, flash) in [
        ("s", include_bytes!("can-s.bin").as_slice()),
        ("3", include_bytes!("can-3.bin").as_slice()),
    ] {
        println!("opt-level={opt}, {} flash bytes", flash.len());
        let (board, cpu) = setup(flash);
        traffic(board.clone(), cpu.clone(), false);
        traffic(board.clone(), cpu.clone(), true);
        fd_echo(flash);
        overflow(board.clone(), cpu.clone());
        receive_sweep(board, cpu);
    }
}
