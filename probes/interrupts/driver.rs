//! RM0468 Rev 3 Tables 7, 98 and 140. PM0253 Rev 6 §§2.4 and 4.2–4.
use keel_thumb_interp::{Bus, Cpu, Fault, SystemException};
use plimsoll::stm32h723::{Exception, Interrupts};

const FLASH: u32 = 0x0800_0000;
const DTCM: u32 = 0x2000_0000;
const SRAM1: u32 = 0x3000_0000;
const DMA: Exception = Exception::External(11);
const FRAME: [u8; 4] = [0x51, 0xc0, 0x73, 0x84];

struct Board<'a> {
    flash: &'a [u8],
    dtcm: [u8; 4096],
    rx: [u8; 4],
    devices: Interrupts,
    events: Vec<(u32, u16)>,
}

fn range(addr: u32, base: u32, len: usize) -> Option<std::ops::Range<usize>> {
    let start = addr.checked_sub(base)? as usize;
    Some(start..start.checked_add(len)?)
}

impl Bus for Board<'_> {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), Fault> {
        if let Some(bytes) = range(addr, FLASH, dst.len()).and_then(|r| self.flash.get(r)) {
            dst.copy_from_slice(bytes);
        } else if let Some(bytes) = range(addr, DTCM, dst.len()).and_then(|r| self.dtcm.get(r)) {
            dst.copy_from_slice(bytes);
        } else if let Some(bytes) = range(addr, SRAM1, dst.len()).and_then(|r| self.rx.get(r)) {
            dst.copy_from_slice(bytes);
        } else {
            self.devices
                .read(addr, dst)
                .map_err(|_| Fault::Read(addr))?;
        }
        Ok(())
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), Fault> {
        if let Some(bytes) = range(addr, DTCM, src.len()).and_then(|r| self.dtcm.get_mut(r)) {
            bytes.copy_from_slice(src);
            if addr == DTCM {
                let event = u32::from_le_bytes(src.try_into().unwrap());
                self.events
                    .push((event, self.devices.active().map_or(0, Exception::number)));
            }
            Ok(())
        } else {
            self.devices
                .write(addr, src)
                .map_err(|_| Fault::Write(addr))
        }
    }
}

impl<'a> Board<'a> {
    fn boot(flash: &'a [u8]) -> (Self, Cpu) {
        let mut board = Self {
            flash,
            dtcm: [0; 4096],
            rx: [0; 4],
            devices: Interrupts::default(),
            events: Vec::new(),
        };
        let mut cpu = Cpu::new(board.word(FLASH + 4).unwrap()).unwrap();
        cpu.set_sp(board.word(FLASH).unwrap()).unwrap();
        (board, cpu)
    }

    fn word(&mut self, addr: u32) -> Result<u32, Fault> {
        let mut bytes = [0; 4];
        self.read(addr, &mut bytes)?;
        Ok(u32::from_le_bytes(bytes))
    }

    fn dispatch(&mut self, cpu: &mut Cpu) -> Result<(), Fault> {
        let mask = cpu.interrupts_masked();
        let Some((source, slot)) = self.devices.select(mask) else {
            return Ok(());
        };
        let handler = self.word(slot)?;
        let entered = match source {
            Exception::External(irq) => cpu.preempt_irq(irq, handler, self)?,
            Exception::SysTick => {
                cpu.preempt_system_exception(SystemException::SysTick, handler, self)?
            }
            Exception::PendSv => {
                cpu.preempt_system_exception(SystemException::PendSv, handler, self)?
            }
        };
        assert!(entered, "CPU refused eligible exception {source:?}");
        self.devices.accept(source, mask).unwrap();
        assert_eq!(cpu.ipsr(), source.number());
        Ok(())
    }

    fn step(&mut self, cpu: &mut Cpu) -> Result<Option<u8>, Fault> {
        self.dispatch(cpu)?;
        let pc = cpu.pc();
        let code = pc
            .checked_sub(FLASH)
            .and_then(|offset| self.flash.get(offset as usize..))
            .ok_or(Fault::Unmapped(pc))?;
        let source = self.devices.active();
        let marker = cpu.step_with_bus(code, self)?;
        if let Some(old) = source
            && cpu.ipsr() != old.number()
        {
            self.devices.complete(old).unwrap();
        }
        assert_eq!(
            cpu.ipsr(),
            self.devices.active().map_or(0, Exception::number)
        );
        Ok(marker)
    }

    fn offer(&mut self, byte: u8, fail: bool) {
        let rx = &mut self.rx;
        let accepted = self
            .devices
            .usart3_rx(byte, |addr, value| {
                if fail {
                    assert_eq!(addr, SRAM1 + 2);
                    return false;
                }
                let Some(slot) = addr
                    .checked_sub(SRAM1)
                    .and_then(|offset| rx.get_mut(offset as usize))
                else {
                    return false;
                };
                *slot = value;
                true
            })
            .unwrap();
        assert!(accepted, "dropped USART3 request");
    }
}

fn replay(image: &str, inject_error: bool) {
    let flash = std::fs::read(image).unwrap();
    let (mut board, mut cpu) = Board::boot(&flash);
    let mut fail = inject_error;
    let mut expected = vec![(1, 0), (2, 0), (3, 15), (4, 27), (5, 15)];
    if inject_error {
        expected.extend([(10, 27), (3, 15), (4, 27), (5, 15)]);
    }
    expected.extend([(6, 27), (7, 15), (8, 14)]);
    for _ in 0..4096 {
        let seen = board.events.len();
        let stop = board
            .step(&mut cpu)
            .unwrap_or_else(|e| panic!("{image}, PC {:#x}, {:?}: {e}", cpu.pc(), board.events));
        if let Some(reason) = stop {
            assert_eq!(reason, 42, "{image}: {:?}", board.events);
            assert_eq!(board.events, expected);
            assert_eq!(board.rx, FRAME);
            assert_eq!(cpu.ipsr(), 0);
            assert_eq!(cpu.registers()[13], DTCM + 4096);
            assert_eq!(board.devices.select(false), None);
            assert_eq!(board.word(0x4002_0014), Ok(0));
            assert_eq!(board.word(0x4002_0000), Ok(0));
            println!(
                "{image} passed with DMA write fault = {inject_error}, {:?}",
                board.events
            );
            return;
        }
        if board.events.len() == seen {
            continue;
        }
        assert!(
            expected.starts_with(&board.events),
            "{image}: {:?}",
            board.events
        );
        match board.events[seen].0 {
            1 => {
                assert!(cpu.interrupts_masked());
                board.devices.advance(3, 0).unwrap();
                assert_eq!(board.devices.select(false), None);
                board.devices.advance(1, 0).unwrap();
                assert_eq!(board.devices.select(true), None);
                assert_eq!(
                    board.devices.select(false),
                    Some((Exception::SysTick, 0x0800_043c))
                );
            }
            2 => assert!(cpu.interrupts_masked()),
            3 => {
                // The failed attempt must leave different bytes from the retry.
                board.offer(if fail { 0xd0 } else { FRAME[0] }, false);
                assert_eq!(board.devices.select(false), None);
                board.offer(if fail { 0x0d } else { FRAME[1] }, false);
                assert_eq!(board.devices.select(false), Some((DMA, 0x0800_046c)));
            }
            5 => {
                board.offer(FRAME[2], fail);
                if !fail {
                    board.offer(FRAME[3], false);
                }
                fail = false;
            }
            10 => assert_eq!(board.rx, [0xd0, 0x0d, 0, 0]),
            4 | 6 | 7 | 8 => assert_eq!(board.devices.select(false), None),
            _ => unreachable!(),
        }
    }
    panic!(
        "{image}: instruction limit at {:#x}, {:?}",
        cpu.pc(),
        board.events
    );
}

#[test]
fn dma_preempts_systick_and_pendsv_waits_for_both_handlers() {
    for image in ["probe-O0.bin", "probe-O2.bin"] {
        replay(image, false);
        replay(image, true);
    }
}

#[test]
fn a_failed_vector_fetch_or_entry_does_not_consume_systick() {
    let flash = std::fs::read("probe-O2.bin").unwrap();
    let (mut board, mut cpu) = Board::boot(&flash);
    board
        .devices
        .write(0xe000_ed04, &(1u32 << 26).to_le_bytes())
        .unwrap();
    let before = cpu.clone();
    assert_eq!(board.dispatch(&mut cpu), Err(Fault::Read(0x3c)));
    board
        .devices
        .write(0xe000_ed08, &FLASH.to_le_bytes())
        .unwrap();
    assert_eq!(board.dispatch(&mut cpu), Err(Fault::InvalidTarget(0)));
    assert_eq!(cpu, before);
    assert_eq!(board.devices.active(), None);
    board
        .devices
        .write(0xe000_ed08, &(FLASH + 0x400).to_le_bytes())
        .unwrap();
    board.dispatch(&mut cpu).unwrap();
    assert_eq!(cpu.ipsr(), 15);
}
