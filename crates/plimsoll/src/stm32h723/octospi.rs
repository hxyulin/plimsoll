//! STM32H723 RM0468 Rev 3 §§25.4.8, 25.7.1–10 and 25.7.14–17.
//! Regular-command SDR, excluding the silicon anomalies in ES0491 Rev 9 §2.8.

use super::RegisterError;
use RegisterError::{Access, Configuration, State};
use std::collections::VecDeque;

const EN: u32 = 1;
const READ: u32 = 1 << 28;
const DEPTH: usize = 32;
const TCF: u32 = 2;
const FTF: u32 = 4;
const BUSY: u32 = 32;

/// Instruction, address or alternate bytes in transmission order, most significant byte first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OctoSpiPhase {
    /// Low bits selected by the size field.
    pub value: u32,
    /// Number of transmitted bytes, one through four.
    pub bytes: u8,
    /// Number of parallel serial lines, one or four.
    pub lines: u8,
}

fn lines(mode: u32) -> u8 {
    match mode & 7 {
        1 => 1,
        3 => 4,
        _ => 0,
    }
}

fn phase(mode: u32, value: u32) -> Option<OctoSpiPhase> {
    let lines = lines(mode);
    let bytes = ((mode >> 4) & 3) as u8 + 1;
    let mask = u32::MAX >> (8 * (4 - bytes));
    (lines != 0).then_some(OctoSpiPhase {
        value: value & mask,
        bytes,
        lines,
    })
}

/// One indirect command. The external peer assigns all opcode and memory semantics.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OctoSpiTransaction {
    /// Optional instruction phase.
    pub instruction: Option<OctoSpiPhase>,
    /// Optional address phase.
    pub address: Option<OctoSpiPhase>,
    /// Optional alternate-byte phase.
    pub alt_bytes: Option<OctoSpiPhase>,
    /// Serial clock periods before data.
    pub dummy_cycles: u8,
    /// Zero for no data phase, otherwise one or four.
    pub data_lines: u8,
    /// Programmed number of data bytes.
    pub data_len: u32,
    /// True for indirect reads.
    pub read: bool,
    /// Bytes already shifted out, excluding bytes still in the FIFO.
    pub write_data: Vec<u8>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Transfer {
    command: OctoSpiTransaction,
    header_left: u32,
    byte_phase: u32,
    transferred: u32,
    reply: Option<Vec<u8>>,
}

/// OCTOSPI indirect controller with a 32-byte FIFO and explicit kernel clocks.
///
/// Offsets are peripheral-relative. Inspect [Self::pending] and provide [Self::supply_read]
/// for a read. Drain [Self::take_completed] for peer-visible transactions.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct OctoSpi {
    cr: u32,
    dcr: [u32; 4],
    flags: u32,
    dlr: u32,
    ar: u32,
    ccr: u32,
    tcr: u32,
    ir: u32,
    abr: u32,
    fifo: VecDeque<u8>,
    active: Option<Transfer>,
    completed: VecDeque<OctoSpiTransaction>,
}

impl OctoSpi {
    fn busy(&self) -> bool {
        self.active.is_some() || !self.fifo.is_empty()
    }

    fn status(&self) -> u32 {
        let level = self.fifo.len() as u32;
        let threshold = (self.cr >> 8) & 31;
        let ready = if self.cr & READ != 0 {
            level > threshold || self.active.is_none() && level != 0
        } else {
            self.cr & EN != 0 && DEPTH as u32 - level > threshold
        };
        self.flags | level << 8 | if self.busy() { BUSY } else { 0 } | if ready { FTF } else { 0 }
    }

    /// Whether an enabled threshold or completion flag is set.
    pub fn interrupt_pending(&self) -> bool {
        self.status() & (self.cr >> 16) & (FTF | TCF) != 0
    }

    /// Read a configuration or status word.
    ///
    /// # Errors
    /// Rejects unsupported registers, unaligned accesses and word reads of DR.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.cr,
            8 | 12 | 16 | 20 => self.dcr[(offset / 4 - 2) as usize],
            0x20 => self.status(),
            0x40 => self.dlr,
            0x48 => self.ar,
            0x100 => self.ccr,
            0x108 => self.tcr,
            0x110 => self.ir,
            0x120 => self.abr,
            _ => return Err(Access),
        })
    }

    /// Write a register. IR or AR starts a read or a command without write data.
    ///
    /// # Errors
    /// Rejects unsupported modes, fields, undefined lengths and configuration while busy.
    /// A trigger needs EN and a command within the configured device size.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0x24 if value & !0x1b == 0 => self.flags &= !value,
            0x24 => return Err(Configuration),
            0 | 8 | 12 | 16 | 20 | 0x40 | 0x48 | 0x100 | 0x108 | 0x110 | 0x120 if self.busy() => {
                return Err(State);
            }
            0 if value & !0x1007_1f01 == 0 => self.cr = value,
            8 if value & !0x031f_3f0b == 0 => self.dcr[0] = value,
            12 if value <= 255 => self.dcr[1] = value,
            16 if value & !0x001f_00ff == 0 => self.dcr[2] = value,
            20 => self.dcr[3] = value,
            0x40 if value != u32::MAX => self.dlr = value,
            0x100
                if value & !0x0737_3737 == 0
                    && [0, 8, 16, 24]
                        .into_iter()
                        .all(|shift| matches!((value >> shift) & 7, 0 | 1 | 3)) =>
            {
                self.ccr = value
            }
            0x108 if value & !0x5000_001f == 0 => self.tcr = value,
            0x120 => self.abr = value,
            0x48 | 0x110 => {
                let address = offset == 0x48;
                let (ir, ar) = if address {
                    (self.ir, value)
                } else {
                    (value, self.ar)
                };
                let needs_data = self.cr & READ == 0 && lines(self.ccr >> 24) != 0;
                if !needs_data && address == (lines(self.ccr >> 8) != 0) {
                    self.start(ir, ar)?;
                }
                self.ir = ir;
                self.ar = ar;
            }
            0 | 8 | 12 | 16 | 0x40 | 0x100 | 0x108 => return Err(Configuration),
            _ => return Err(Access),
        }
        Ok(())
    }

    fn start(&mut self, ir: u32, ar: u32) -> Result<(), RegisterError> {
        if self.cr & EN == 0 {
            return Err(State);
        }
        let data_lines = lines(self.ccr >> 24);
        let data_len = if data_lines == 0 { 0 } else { self.dlr + 1 };
        let command = OctoSpiTransaction {
            instruction: phase(self.ccr, ir),
            address: phase(self.ccr >> 8, ar),
            alt_bytes: phase(self.ccr >> 16, self.abr),
            dummy_cycles: (self.tcr & 31) as u8,
            data_lines,
            data_len,
            read: self.cr & READ != 0,
            write_data: Vec::new(),
        };
        if command.instruction.is_none() && command.address.is_none()
            || command.read && data_len == 0
        {
            return Err(Configuration);
        }
        let mut cycles = u32::from(command.dummy_cycles);
        for p in [command.instruction, command.address, command.alt_bytes]
            .into_iter()
            .flatten()
        {
            cycles += u32::from(p.bytes * 8 / p.lines);
        }
        // Exclude split transfers (NCS boundary or refresh), including ES0491 §2.8.7.
        if let Some(addr) = command.address {
            let last = u64::from(addr.value) + u64::from(data_len.saturating_sub(1));
            let boundary = self.dcr[2] >> 16;
            if last >= 2u64 << ((self.dcr[0] >> 16) & 31)
                || boundary != 0 && last >> boundary != u64::from(addr.value) >> boundary
            {
                return Err(Configuration);
            }
        }
        let refresh = self.dcr[3];
        let duration = u64::from(cycles) + u64::from(data_len) * 8 / u64::from(data_lines.max(1));
        if refresh != 0 && duration > u64::from(refresh) + if command.read { 4 } else { 1 } {
            return Err(Configuration);
        }
        self.active = Some(Transfer {
            command,
            header_left: cycles * (self.dcr[1] + 1),
            byte_phase: 0,
            transferred: 0,
            reply: None,
        });
        Ok(())
    }

    /// Write one byte to DR, starting an indirect write on the first byte.
    ///
    /// # Errors
    /// Requires offset 0x50, an enabled write data phase and room in the transfer and FIFO.
    pub fn write8(&mut self, offset: u32, byte: u8) -> Result<(), RegisterError> {
        if offset != 0x50 {
            return Err(Access);
        }
        if self.cr & READ != 0 || lines(self.ccr >> 24) == 0 || self.fifo.len() == DEPTH {
            return Err(State);
        }
        if let Some(active) = &self.active {
            if self.fifo.len() as u32 >= active.command.data_len - active.transferred {
                return Err(State);
            }
        } else {
            self.start(self.ir, self.ar)?;
        }
        self.fifo.push_back(byte);
        Ok(())
    }

    /// Consume one received DR byte. The final read releases BUSY after wire completion.
    ///
    /// # Errors
    /// Requires offset 0x50 and an available read byte.
    pub fn read8(&mut self, offset: u32) -> Result<u8, RegisterError> {
        if offset != 0x50 {
            return Err(Access);
        }
        if self.cr & READ == 0 {
            return Err(State);
        }
        self.fifo.pop_front().ok_or(State)
    }

    /// Inspect the command currently on the wire.
    pub fn pending(&self) -> Option<&OctoSpiTransaction> {
        self.active.as_ref().map(|transfer| &transfer.command)
    }

    /// Provide the read data in wire order. No clocks elapse here.
    ///
    /// # Errors
    /// Rejects duplicate replies, wrong lengths and replies outside a read.
    pub fn supply_read(&mut self, bytes: &[u8]) -> Result<(), RegisterError> {
        let active = self.active.as_mut().ok_or(State)?;
        if !active.command.read || active.reply.is_some() {
            return Err(State);
        }
        if bytes.len() != active.command.data_len as usize {
            return Err(Configuration);
        }
        active.reply = Some(bytes.to_vec());
        Ok(())
    }

    /// Remove the oldest wire-complete command, independently of the TCF latch.
    pub fn take_completed(&mut self) -> Option<OctoSpiTransaction> {
        self.completed.pop_front()
    }

    /// Supply clocks before PRESCALER division. A blocked FIFO or missing reply stalls data.
    pub fn advance_kernel_clocks(&mut self, mut clocks: u32) {
        let Some(active) = &mut self.active else {
            return;
        };
        let header = clocks.min(active.header_left);
        active.header_left -= header;
        clocks -= header;
        if active.header_left != 0 {
            return;
        }
        while active.transferred < active.command.data_len {
            if active.command.read {
                if self.fifo.len() == DEPTH || active.reply.is_none() {
                    return;
                }
            } else if self.fifo.is_empty() {
                return;
            }
            let period = 8 * (self.dcr[1] + 1) / u32::from(active.command.data_lines);
            let needed = period - active.byte_phase;
            if clocks < needed {
                active.byte_phase += clocks;
                return;
            }
            clocks -= needed;
            active.byte_phase = 0;
            if let Some(reply) = &active.reply {
                self.fifo.push_back(reply[active.transferred as usize]);
            } else if let Some(byte) = self.fifo.pop_front() {
                active.command.write_data.push(byte);
            }
            active.transferred += 1;
        }
        if let Some(done) = self.active.take() {
            self.completed.push_back(done.command);
            self.flags |= TCF;
        }
    }
}
