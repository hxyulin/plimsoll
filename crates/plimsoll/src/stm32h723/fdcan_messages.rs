//! FDCAN1. RM0468 Rev 3 §§61.4.1–3, 18–19, 21 and 61.5.1–47.
use super::{CanLevel, FdcanRecovery, PEA, Phase, RegisterError};
use RegisterError::{Access, Configuration, State};

const BASE: u32 = 0x4000_a000;
const RAM: u32 = 0x4000_ac00;
const RAM_SIZE: usize = 0x2800;
// Word indices within one M_CAN register block.
const DBTP: usize = 0x0c / 4;
const TEST: usize = 0x10 / 4;
const CCCR: usize = 0x18 / 4;
const NBTP: usize = 0x1c / 4;
const TSCC: usize = 0x20 / 4;
const TSCV: usize = 0x24 / 4;
const ECR: usize = 0x40 / 4;
const PSR: usize = 0x44 / 4;
const TDCR: usize = 0x48 / 4;
const IR: usize = 0x50 / 4;
const IE: usize = 0x54 / 4;
const ILS: usize = 0x58 / 4;
const ILE: usize = 0x5c / 4;
const GFC: usize = 0x80 / 4;
const SIDFC: usize = 0x84 / 4;
const XIDFC: usize = 0x88 / 4;
const RXF0C: usize = 0xa0 / 4;
const RXF0S: usize = 0xa4 / 4;
const RXF0A: usize = 0xa8 / 4;
const RXBC: usize = 0xac / 4;
const RXF1C: usize = 0xb0 / 4;
const RXF1S: usize = 0xb4 / 4;
const RXF1A: usize = 0xb8 / 4;
const RXESC: usize = 0xbc / 4;
const TXBC: usize = 0xc0 / 4;
const TXFQS: usize = 0xc4 / 4;
const TXESC: usize = 0xc8 / 4;
const TXBRP: usize = 0xcc / 4;
const TXBAR: usize = 0xd0 / 4;
const TXBTO: usize = 0xd8 / 4;
const TXBTIE: usize = 0xe0 / 4;
const TXEFC: usize = 0xf0 / 4;

const TC: u32 = 1 << 9;
const ELO: u32 = 1 << 22;
const FDOE: u32 = 1 << 8;
const BRSE: u32 = 1 << 9;
const FDF: u32 = 1 << 21;
const BRS: u32 = 1 << 20;
const LENGTHS: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];

/// A standard identifier data frame at a frame boundary.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CanFrame {
    /// Eleven-bit arbitration identifier.
    pub id: u16,
    /// Payload with an exact DLC encoding.
    pub data: Vec<u8>,
    /// Flexible data rate format.
    pub fd: bool,
    /// Switch to data phase timing.
    pub brs: bool,
}

#[derive(Debug, Clone, Default, Eq, PartialEq)]
struct Fifo {
    get: u32,
    put: u32,
    fill: u32,
}

impl Fifo {
    fn indices(&self) -> u32 {
        (self.get << 8) | (self.put << 16)
    }

    fn push(&mut self, size: u32) {
        self.put = (self.put + 1) % size;
        self.fill += 1;
    }

    fn release(&mut self, index: u32, size: u32) -> Option<u32> {
        if index >= size {
            return None;
        }
        let count = (index + size - self.get) % size + 1;
        if count > self.fill {
            return None;
        }
        self.get = (index + 1) % size;
        self.fill -= count;
        Some(count)
    }
}

fn element(config: u32, esc: u32, index: u32) -> core::ops::Range<usize> {
    let stride = 8 + [8, 12, 16, 20, 24, 32, 48, 64][(esc & 7) as usize];
    let start = (config & 0xfffc) as usize + index as usize * stride;
    start..start + stride
}

/// One clocked FDCAN1 with exclusive use of the 10 KiB message RAM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fdcan1 {
    recovery: FdcanRecovery,
    regs: [u32; 64],
    ram: [u8; RAM_SIZE],
    tx: Fifo,
    rx: [Fifo; 2],
}

impl Default for Fdcan1 {
    fn default() -> Self {
        let mut regs = [0; 64];
        regs[0] = 0x3214_1218;
        regs[1] = 0x8765_4321;
        regs[DBTP] = 0xa33;
        regs[PSR] = 0x700;
        Self {
            regs,
            recovery: FdcanRecovery::default(),
            ram: [0; RAM_SIZE],
            tx: Fifo::default(),
            rx: Default::default(),
        }
    }
}

fn index(addr: u32) -> Result<usize, RegisterError> {
    if !addr.is_multiple_of(4) || !(BASE..BASE + 0x100).contains(&addr) {
        return Err(Access);
    }
    Ok(((addr - BASE) / 4) as usize)
}

impl Fdcan1 {
    pub(crate) fn lines(&self) -> [bool; 2] {
        let active = self.recovery.flags & self.regs[IE];
        let select = self.regs[ILS];
        [
            active & !select != 0 && self.regs[ILE] & 1 != 0,
            active & select != 0 && self.regs[ILE] & 2 != 0,
        ]
    }

    fn tx_size(&self) -> u32 {
        self.regs[TXBC] >> 24
    }

    fn rx_size(&self, n: usize) -> u32 {
        (self.regs[[RXF0C, RXF1C][n]] >> 16) & 127
    }

    /// Read one aligned register or RAM word at its absolute address.
    /// Reading ECR consumes CEL. Reading PSR consumes error and FD indications.
    ///
    /// # Errors
    /// Rejects unsupported addresses.
    pub fn read32(&mut self, addr: u32) -> Result<u32, RegisterError> {
        if (RAM..RAM + RAM_SIZE as u32).contains(&addr) && addr.is_multiple_of(4) {
            let i = (addr - RAM) as usize;
            return Ok(u32::from_le_bytes(self.ram[i..i + 4].try_into().unwrap()));
        }
        let reg = index(addr)?;
        Ok(match reg {
            CCCR | NBTP | IR => self.recovery.read32(addr - BASE)? | self.regs[reg],
            PSR => {
                let extra = core::mem::replace(&mut self.regs[PSR], 0x700);
                self.recovery.read32(0x44)? & !0x700 | extra | self.error_state()
            }
            ECR => {
                let rec = if self.recovery.phase == Phase::Recovering {
                    129 - self.recovery.groups_left
                } else {
                    (self.regs[ECR] >> 8) & 127
                };
                let rp = if self.recovery.phase == Phase::Recovering {
                    0
                } else {
                    self.regs[ECR] & (1 << 15)
                };
                let value = (self.regs[ECR] & !0xff00) | (rec << 8) | rp;
                self.regs[ECR] &= 0xffff;
                value
            }
            0 | 1 | DBTP | TEST | TSCC | TSCV | TDCR | IE | ILS | ILE | GFC | SIDFC | XIDFC
            | RXF0C | RXF0A | RXBC | RXF1C | RXF1A | RXESC | TXBC | TXESC | TXBRP | TXBTO
            | TXBTIE | TXEFC => self.regs[reg],
            TXBAR => 0,
            TXFQS if self.tx_size() == 0 => 0,
            TXFQS => {
                let free = self.tx_size() - self.tx.fill;
                free | self.tx.indices() | u32::from(free == 0) << 21
            }
            RXF0S | RXF1S => {
                let n = usize::from(reg == RXF1S);
                let fifo = &self.rx[n];
                let full = fifo.fill != 0 && fifo.fill == self.rx_size(n);
                let lost = self.recovery.flags >> (3 + 4 * n) & 1;
                fifo.fill | fifo.indices() | u32::from(full) << 24 | lost << 25
            }
            _ => return Err(Access),
        })
    }

    /// Write one aligned register or RAM word at its absolute address.
    ///
    /// # Errors
    /// Rejects unsupported modes, protected writes, invalid acknowledgements and FIFO gaps.
    pub fn write32(&mut self, addr: u32, value: u32) -> Result<(), RegisterError> {
        if (RAM..RAM + RAM_SIZE as u32).contains(&addr) && addr.is_multiple_of(4) {
            let i = (addr - RAM) as usize;
            self.ram[i..i + 4].copy_from_slice(&value.to_le_bytes());
            return Ok(());
        }
        let reg = index(addr)?;
        let config = self.recovery.configuration;
        match reg {
            CCCR => {
                if value & !0x303 != 0 {
                    return Err(Configuration);
                }
                if !config && value & 0x300 != self.regs[CCCR] {
                    return Err(State);
                }
                self.recovery.write32(0x18, value & 3)?;
                self.regs[CCCR] = value & 0x300;
                if !config && self.recovery.configuration {
                    self.tx = Fifo::default();
                    self.rx = Default::default();
                    self.regs[TXBRP] = 0;
                    self.regs[TXBTO] = 0;
                }
            }
            NBTP | IR => self.recovery.write32(addr - BASE, value)?,
            IE | ILS if value >> 30 == 0 => self.regs[reg] = value,
            ILE if value <= 3 => self.regs[reg] = value,
            TXBTIE => self.regs[reg] = value,
            TSCV => self.regs[TSCV] = 0,
            RXF0A | RXF1A => {
                let n = usize::from(reg == RXF1A);
                self.rx[n].release(value, self.rx_size(n)).ok_or(State)?;
                self.regs[reg] = value;
            }
            TXBAR => {
                if config {
                    return Err(State);
                }
                let size = self.tx_size();
                let add = value & ((1u64 << size) - 1) as u32 & !self.regs[TXBRP];
                let mut put = self.tx.put;
                let mut remaining = add;
                while remaining != 0 {
                    if remaining & (1 << put) == 0 {
                        return Err(State);
                    }
                    remaining &= !(1 << put);
                    put = (put + 1) % size;
                }
                self.regs[TXBRP] |= add;
                self.regs[TXBTO] &= !add;
                self.tx.put = put;
                self.tx.fill += add.count_ones();
            }
            IE | ILS | ILE => return Err(Configuration),
            _ => {
                let valid = match reg {
                    TEST => value == 0,
                    DBTP => value & !0x1f_1fff == 0 && (value & 15) <= ((value >> 4) & 15),
                    TDCR => value & !0x7f7f == 0,
                    TSCC => value <= 1,
                    GFC => value <= 63,
                    SIDFC => value & 0xff00_0003 == 0 && value >> 16 <= 128,
                    XIDFC => value & 0xff80_0003 == 0 && value >> 16 <= 64,
                    RXF0C | RXF1C => {
                        value & 0x8080_0003 == 0 && (value >> 16) & 127 <= 64 && value >> 24 <= 64
                    }
                    RXBC => value & !0xfffc == 0,
                    RXESC => value & !0x777 == 0,
                    TXBC => value & 0xc0ff_0003 == 0 && value >> 24 <= 32,
                    TXESC => value <= 7,
                    TXEFC => {
                        value & 0xc0c0_0003 == 0 && (value >> 16) & 63 <= 32 && value >> 24 <= 32
                    }
                    _ => return Err(Access),
                };
                if !config {
                    return Err(State);
                }
                if !valid {
                    return Err(Configuration);
                }
                if reg == TSCC && value == 0 {
                    self.regs[TSCV] = 0;
                }
                self.regs[reg] = value;
            }
        }
        Ok(())
    }

    /// Supply nominal samples for integration, timestamp ticks and bus-off recovery.
    pub fn observe_bits(&mut self, level: CanLevel, bits: u32) {
        if self.regs[TSCC] == 1 && !self.recovery.init() {
            let time = u64::from(self.regs[TSCV]) + u64::from(bits);
            if time > 65535 {
                self.recovery.flags |= 1 << 16;
            }
            self.regs[TSCV] = time as u32 & 65535;
        }
        let recovering = self.recovery.phase == Phase::Recovering;
        self.recovery.observe_bits(level, bits);
        if recovering && self.recovery.phase != Phase::Recovering {
            self.regs[ECR] &= !255;
        }
    }

    fn error_state(&self) -> u32 {
        let tec = self.regs[ECR] & 255;
        let rec = (self.regs[ECR] >> 8) & 127;
        let rp = self.regs[ECR] & (1 << 15) != 0;
        let ep = tec >= 128 || rp;
        let ew = tec >= 96 || rec >= 96 || rp;
        (u32::from(ew) << 6) | (u32::from(ep) << 5)
    }

    fn set_tec(&mut self, count: u32) {
        let old = self.error_state();
        self.regs[ECR] = self.regs[ECR] & !255 | count;
        self.recovery.flags |= (old ^ self.error_state()) << 18;
    }

    /// Whether hardware timestamping is valid with the current bit-rate-switch setting
    /// (RM0468 Rev 3 §61.5.8: internal timestamps `TSCC.TSS=1` must not be used with `BRSE=1`).
    pub fn timestamp_valid_for_brs(&self) -> bool {
        !(self.regs[TSCC] == 1 && self.regs[CCCR] & BRSE != 0)
    }

    /// Fail one pending transmission with a missing ACK (`LEC = 3`, ISO 11898-1 §12.1.4.2).
    ///
    /// Unlike bit errors, missing ACKs increment `TEC` only while below Error-Passive (`128`)
    /// and never force Bus-Off, leaving the frame queued in `TXBRP`.
    ///
    /// # Errors
    /// Requires a ready transmitter and a valid pending element.
    pub fn tx_ack_error(&mut self) -> Result<(), RegisterError> {
        self.pending()?.ok_or(State)?;
        self.recovery.flags |= PEA;
        self.recovery.last_error = 3;
        if self.regs[ECR] >> 16 == 255 {
            self.recovery.flags |= ELO;
        } else {
            self.regs[ECR] += 1 << 16;
        }
        let tec = self.regs[ECR] & 255;
        if tec < 128 {
            self.set_tec(tec + 8);
        }
        Ok(())
    }

    /// Inject a receive protocol error (`lec` in `1..=6`: stuff, form, ack, bit1, bit0, crc).
    ///
    /// Increments `REC` up to the Error-Passive ceiling (`128`, setting `ECR.RP`) without
    /// causing Bus-Off (RM0468 §61.5.12–13).
    ///
    /// # Errors
    /// Requires a synchronized controller (`Idle` or `Hold`) and `lec` in `1..=6`.
    pub fn rx_error(&mut self, lec: u8) -> Result<(), RegisterError> {
        if !matches!(self.recovery.phase, Phase::Idle | Phase::Hold) {
            return Err(State);
        }
        if !(1..=6).contains(&lec) {
            return Err(Configuration);
        }
        self.recovery.flags |= PEA;
        self.recovery.last_error = u32::from(lec);
        if self.regs[ECR] >> 16 == 255 {
            self.recovery.flags |= ELO;
        } else {
            self.regs[ECR] += 1 << 16;
        }
        let old = self.error_state();
        let rp = self.regs[ECR] & (1 << 15) != 0;
        let rec = (self.regs[ECR] >> 8) & 127;
        if !rp {
            if rec >= 127 {
                self.regs[ECR] = (self.regs[ECR] & !0xff00) | (127 << 8) | (1 << 15);
            } else {
                self.regs[ECR] = (self.regs[ECR] & !0x7f00) | ((rec + 1) << 8);
            }
        }
        self.recovery.flags |= (old ^ self.error_state()) << 18;
        Ok(())
    }

    /// Fail one pending attempt with a nominal bit-zero error.
    ///
    /// # Errors
    /// Requires a ready transmitter and a valid pending element.
    pub fn tx_bit_error(&mut self) -> Result<(), RegisterError> {
        self.pending()?.ok_or(State)?;
        self.recovery.flags |= PEA;
        self.recovery.last_error = 5;
        if self.regs[ECR] >> 16 == 255 {
            self.recovery.flags |= ELO;
        } else {
            self.regs[ECR] += 1 << 16;
        }
        let count = (self.regs[ECR] & 255) + 8;
        if count > 255 {
            self.recovery.phase = Phase::BusOff;
            self.recovery.flags |= 1 << 25;
        } else {
            self.set_tec(count);
        }
        Ok(())
    }

    /// Inspect the FIFO head eligible for the next arbitration.
    ///
    /// # Errors
    /// Rejects out-of-range elements, extended or remote frames and Tx event requests.
    pub fn pending(&self) -> Result<Option<CanFrame>, RegisterError> {
        if self.recovery.tx_inhibited() || self.tx.fill == 0 {
            return Ok(None);
        }
        let bytes = self
            .ram
            .get(element(self.regs[TXBC], self.regs[TXESC], self.tx.get))
            .ok_or(Configuration)?;
        let id = u32::from_le_bytes(bytes[..4].try_into().unwrap());
        let header = u32::from_le_bytes(bytes[4..8].try_into().unwrap());
        if id & (3 << 29) != 0 || header & (1 << 23) != 0 {
            return Err(Configuration);
        }
        let fd = header & FDF != 0 && self.regs[CCCR] & FDOE != 0;
        let brs = fd && header & BRS != 0 && self.regs[CCCR] & BRSE != 0;
        let dlc = ((header >> 16) & 15) as usize;
        let len = if fd { LENGTHS[dlc] } else { dlc.min(8) };
        let mut data = bytes[8..].to_vec();
        data.resize(len, 0xcc);
        Ok(Some(CanFrame {
            id: ((id >> 18) & 2047) as u16,
            data,
            fd,
            brs,
        }))
    }

    fn success(&mut self, brs: bool) {
        if brs {
            self.regs[PSR] &= !0x700;
        } else {
            self.recovery.last_error = 0;
        }
    }

    /// Resolve one bus opportunity against an optional peer. Return the local frame only
    /// on acknowledged transmission. A winning peer is received at the current timestamp.
    ///
    /// # Errors
    /// Rejects ties, incompatible formats, invalid elements and an unsynchronized receiver.
    pub fn arbitrate(
        &mut self,
        peer: Option<&CanFrame>,
    ) -> Result<Option<CanFrame>, RegisterError> {
        let local = self.pending()?;
        if let Some(other) = peer {
            if !matches!(self.recovery.phase, Phase::Idle | Phase::Hold) {
                return Err(State);
            }
            if other.id > 2047
                || !LENGTHS.contains(&other.data.len())
                || (!other.fd && (other.brs || other.data.len() > 8))
                || (other.fd && self.regs[CCCR] & FDOE == 0)
            {
                return Err(Configuration);
            }
            if local.as_ref().is_some_and(|f| f.id == other.id) {
                return Err(Configuration);
            }
            if local.as_ref().is_none_or(|f| other.id < f.id) {
                self.receive(other)?;
                return Ok(None);
            }
        }
        if let Some(frame) = &local {
            let mask = 1 << self.tx.get;
            self.tx.release(self.tx.get, self.tx_size()).unwrap();
            self.set_tec((self.regs[ECR] & 255).saturating_sub(1));
            self.success(frame.brs);
            self.regs[TXBRP] &= !mask;
            self.regs[TXBTO] |= mask;
            if self.regs[TXBTIE] & mask != 0 {
                self.recovery.flags |= TC;
            }
            if self.tx.fill == 0 {
                self.recovery.flags |= 1 << 11;
            }
        }
        Ok(local)
    }

    fn filter(&self, id: u16) -> Result<Option<(usize, u32)>, RegisterError> {
        let config = self.regs[SIDFC];
        let base = (config & 0xfffc) as usize;
        let id = u32::from(id);
        for i in 0..config >> 16 {
            let start = base + 4 * i as usize;
            let bytes = self.ram.get(start..start + 4).ok_or(Configuration)?;
            let word = u32::from_le_bytes(bytes.try_into().unwrap());
            let action = (word >> 27) & 7;
            let a = (word >> 16) & 2047;
            let b = word & 2047;
            if action >= 4 {
                return Err(Configuration);
            }
            let matches = match word >> 30 {
                0 => (a..=b).contains(&id),
                1 => id == a || id == b,
                2 => (a ^ id) & b == 0,
                _ => false,
            };
            if action != 0 && matches {
                return Ok((action != 3).then_some(((action - 1) as usize, i << 24)));
            }
        }
        let fifo = self.regs[GFC] >> 4;
        Ok((fifo < 2).then_some((fifo as usize, 1 << 31)))
    }

    fn receive(&mut self, frame: &CanFrame) -> Result<(), RegisterError> {
        if let Some((n, filter)) = self.filter(frame.id)? {
            let size = self.rx_size(n);
            let fifo = &mut self.rx[n];
            if fifo.fill == size {
                self.recovery.flags |= 8 << (4 * n);
            } else {
                let config = self.regs[[RXF0C, RXF1C][n]];
                let range = element(config, self.regs[RXESC] >> (4 * n), fifo.put);
                let bytes = self.ram.get_mut(range).ok_or(Configuration)?;
                let dlc = LENGTHS
                    .iter()
                    .position(|&len| len == frame.data.len())
                    .unwrap() as u32;
                let header = filter
                    | dlc << 16
                    | u32::from(frame.fd) << 21
                    | u32::from(frame.brs) << 20
                    | self.regs[TSCV];
                bytes[..4].copy_from_slice(&(u32::from(frame.id) << 18).to_le_bytes());
                bytes[4..8].copy_from_slice(&header.to_le_bytes());
                let len = frame.data.len().min(bytes.len() - 8);
                bytes[8..8 + len].copy_from_slice(&frame.data[..len]);
                fifo.push(size);
                let watermark = fifo.fill == config >> 24;
                let flags = 1 | u32::from(watermark) << 1 | u32::from(fifo.fill == size) << 2;
                self.recovery.flags |= flags << (4 * n);
            }
        }
        let old = self.error_state();
        let rp = self.regs[ECR] & (1 << 15) != 0;
        let rec = (self.regs[ECR] >> 8) & 127;
        if rp {
            self.regs[ECR] = (self.regs[ECR] & !0xff00) | (127 << 8);
        } else if rec > 0 {
            self.regs[ECR] = (self.regs[ECR] & !0x7f00) | ((rec - 1) << 8);
        }
        self.recovery.flags |= (old ^ self.error_state()) << 18;
        self.success(frame.brs);
        if frame.fd {
            self.regs[PSR] = self.regs[PSR] & !0x1000 | 0x2000 | u32::from(frame.brs) << 12;
        }
        Ok(())
    }
}
