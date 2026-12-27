//! Keel adapter for the Plimsoll GPIO probes.
use keel_thumb_interp::{Bus, Cpu, Fault};
use plimsoll::stm32h723::GpioOutput;

// RM0468 Rev 3 Table 7. The guest starts at the probe entry with a private DTCM stack.
const FLASH: u32 = 0x0800_0000;
const DTCM: u32 = 0x2000_0000;
const GPIOD: u32 = 0x5802_0c00;
const STACK_BYTES: usize = 1024;

#[derive(Debug, Eq, PartialEq)]
/// A single peripheral store and the complete output latch immediately afterwards.
pub struct Store {
    /// Absolute address on the emulated bus.
    pub addr: u32,
    /// Number of bytes in the transfer.
    pub width: usize,
    /// GPIOD output bits 15 through 0 immediately after the transfer.
    pub latch: u16,
}

struct Board<'a> {
    flash: &'a [u8],
    stack: [u8; STACK_BYTES],
    port: GpioOutput,
    writes: Vec<Store>,
}

fn range(addr: u32, base: u32, len: usize) -> Option<std::ops::Range<usize>> {
    let start = addr.checked_sub(base)? as usize;
    Some(start..start.checked_add(len)?)
}

impl Bus for Board<'_> {
    fn read(&mut self, addr: u32, data: &mut [u8]) -> Result<(), Fault> {
        if let Some(src) = range(addr, FLASH, data.len()).and_then(|r| self.flash.get(r)) {
            data.copy_from_slice(src);
        } else if let Some(src) = range(addr, DTCM, data.len()).and_then(|r| self.stack.get(r)) {
            data.copy_from_slice(src);
        } else {
            let offset = addr.checked_sub(GPIOD).ok_or(Fault::Read(addr))?;
            self.port
                .read(offset, data)
                .map_err(|_| Fault::Read(addr))?;
        }
        Ok(())
    }

    fn write(&mut self, addr: u32, data: &[u8]) -> Result<(), Fault> {
        if let Some(dst) = range(addr, DTCM, data.len()).and_then(|r| self.stack.get_mut(r)) {
            dst.copy_from_slice(data);
            return Ok(());
        }
        let offset = addr.checked_sub(GPIOD).ok_or(Fault::Write(addr))?;
        self.port
            .write(offset, data)
            .map_err(|_| Fault::Write(addr))?;
        // ODR reads have no side effects. Record the state immediately after each store.
        let mut latch = [0; 2];
        self.port.read(0x14, &mut latch).unwrap();
        self.writes.push(Store {
            addr,
            width: data.len(),
            latch: u16::from_le_bytes(latch),
        });
        Ok(())
    }
}

/// Execute a raw Thumb probe from its entry to breakpoint 42.
///
/// # Errors
///
/// Propagates interpreter faults and rejects a probe that runs beyond 512 instructions.
///
/// # Panics
///
/// An unexpected completion marker or a rejected access to the modeled ODR fails the test.
pub fn replay(flash: &[u8], initial: u16) -> Result<Vec<Store>, Fault> {
    let mut board = Board {
        flash,
        stack: [0; STACK_BYTES],
        port: GpioOutput::default(),
        writes: Vec::new(),
    };
    board.port.write(0x14, &initial.to_le_bytes()).unwrap();
    let mut cpu = Cpu::new(FLASH | 1)?;
    cpu.set_sp(DTCM + STACK_BYTES as u32)?;
    for _ in 0..512 {
        let pc = cpu.pc();
        let code = pc
            .checked_sub(FLASH)
            .and_then(|offset| flash.get(offset as usize..))
            .ok_or(Fault::Unmapped(pc))?;
        if let Some(marker) = cpu.step_with_bus(code, &mut board)? {
            assert_eq!(marker, 42, "unexpected breakpoint at {pc:#x}");
            return Ok(board.writes);
        }
    }
    Err(Fault::Limit(cpu.pc()))
}
