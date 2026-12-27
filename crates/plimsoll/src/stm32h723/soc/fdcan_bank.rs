//! Shared M_CAN RAM, FIFO/queue operation and CCU. RM0468 Rev 3 §§61.4–7.
//! Recovery uses the single-controller nominal-bit model.
use super::{CanFrame, CanLevel, FdcanRecovery, RegisterError};
use RegisterError::{Access, Configuration, State};

const BASES: [u32; 3] = [0x4000_a000, 0x4000_a400, 0x4000_d400];
pub(super) const IRQS: [[u16; 2]; 3] = [[19, 21], [20, 22], [159, 160]];
const QUEUE: u32 = 1 << 30;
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

#[derive(Clone, Debug)]
struct Controller {
    recovery: FdcanRecovery,
    regs: [u32; 64],
    rx: [Fifo; 2],
    tx: Fifo,
    lec: Option<u32>,
}

impl Default for Controller {
    fn default() -> Self {
        let mut regs = [0; 64];
        regs[0] = 0x3214_1218;
        regs[1] = 0x8765_4321;
        regs[DBTP] = 0xa33;
        regs[PSR] = 0x700;
        Self {
            regs,
            recovery: FdcanRecovery::default(),
            rx: Default::default(),
            tx: Fifo::default(),
            lec: None,
        }
    }
}

impl Controller {
    fn recovery_reg(&self, offset: u32) -> u32 {
        let mut snapshot = self.recovery;
        snapshot
            .read32(offset)
            .expect("supported recovery register")
    }

    fn flags(&self) -> u32 {
        self.regs[IR] | self.recovery_reg(0x50)
    }

    fn lines(&self) -> [bool; 2] {
        let active = self.flags() & self.regs[IE];
        let select = self.regs[ILS];
        [
            active & !select != 0 && self.regs[ILE] & 1 != 0,
            active & select != 0 && self.regs[ILE] & 2 != 0,
        ]
    }

    fn tx_size(&self) -> u32 {
        self.regs[TXBC] >> 24 & 63
    }

    fn queue(&self) -> bool {
        self.regs[TXBC] & QUEUE != 0
    }

    fn rx_size(&self, n: usize) -> u32 {
        self.regs[[RXF0C, RXF1C][n]] >> 16 & 127
    }

    fn read(&mut self, reg: usize) -> Result<u32, RegisterError> {
        Ok(match reg {
            CCCR | NBTP | IR => self.recovery.read32(reg as u32 * 4)? | self.regs[reg],
            PSR => {
                let extra = core::mem::replace(&mut self.regs[PSR], 0x700);
                let psr = self.recovery.read32(0x44)?;
                psr & !0x707 | extra | self.error_state() | self.lec.take().unwrap_or(psr & 7)
            }
            ECR => {
                let old = self.regs[ECR];
                self.regs[ECR] &= 255;
                old
            }
            TXFQS if self.queue() && self.tx_size() != 0 => {
                let mask = self.free_mask();
                if mask == 0 {
                    1 << 21
                } else {
                    self.tx.put << 16
                }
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
                let lost = self.flags() >> (3 + 4 * n) & 1;
                fifo.fill | fifo.indices() | u32::from(full) << 24 | lost << 25
            }
            _ => return Err(Access),
        })
    }

    fn free_mask(&self) -> u32 {
        ((1u64 << self.tx_size()) - 1) as u32 & !self.regs[TXBRP]
    }

    fn write(&mut self, reg: usize, value: u32) -> Result<(), RegisterError> {
        let config = self.recovery_reg(0x18) & 2 != 0;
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
                if !config && self.recovery_reg(0x18) & 2 != 0 {
                    self.tx = Fifo::default();
                    self.rx = Default::default();
                    self.regs[TXBRP] = 0;
                    self.regs[TXBTO] = 0;
                }
            }
            NBTP => self.recovery.write32(0x1c, value)?,
            IR => {
                self.recovery.write32(0x50, value)?;
                self.regs[IR] &= !value;
            }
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
                let add = value & self.free_mask();
                let mut put = self.tx.put;
                let mut remaining = add;
                while !self.queue() && remaining != 0 {
                    if remaining & (1 << put) == 0 {
                        return Err(State);
                    }
                    remaining &= !(1 << put);
                    put = (put + 1) % size;
                }
                self.regs[TXBRP] |= add;
                self.regs[TXBTO] &= !add;
                // §61.4.2. The queue put index cycles past requested slots.
                if self.queue() && self.free_mask() != 0 {
                    while self.regs[TXBRP] & (1 << put) != 0 {
                        put = (put + 1) % size;
                    }
                }
                self.tx.put = put;
                self.tx.fill += add.count_ones();
            }
            IE | ILS | ILE => return Err(Configuration),
            _ => {
                let valid = match reg {
                    TEST => value == 0,
                    DBTP => value & !0x1f_1fff == 0,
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
                    TXBC => value & 0x80ff_0003 == 0 && (value >> 24) & 63 <= 32,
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

    fn observe(&mut self, level: CanLevel, bits: u32) {
        if self.regs[TSCC] == 1 && self.recovery_reg(0x18) & 1 == 0 {
            let time = u64::from(self.regs[TSCV]) + u64::from(bits);
            if time > 65535 {
                self.regs[IR] |= 1 << 16;
            }
            self.regs[TSCV] = time as u32 & 65535;
        }
        let off = self.recovery_reg(0x44) & 128 != 0;
        self.recovery.observe_bits(level, bits);
        if off && self.recovery_reg(0x44) & 128 == 0 {
            self.regs[ECR] &= !255;
        }
    }

    fn error_state(&self) -> u32 {
        match self.regs[ECR] & 255 {
            0..=95 => 0,
            96..=127 => 0x40,
            _ => 0x60,
        }
    }

    fn set_tec(&mut self, count: u32) {
        let old = self.error_state();
        self.regs[ECR] = self.regs[ECR] & !255 | count;
        self.regs[IR] |= (old ^ self.error_state()) << 18;
    }

    fn error(&mut self, ram: &[u8]) -> Result<(), RegisterError> {
        self.pending(ram)?.ok_or(State)?;
        self.regs[IR] |= 1 << 27;
        self.lec = Some(5);
        if self.regs[ECR] >> 16 == 255 {
            self.regs[IR] |= ELO;
        } else {
            self.regs[ECR] += 1 << 16;
        }
        let count = (self.regs[ECR] & 255) + 8;
        if count > 255 {
            self.recovery.inject_bus_off()?
        } else {
            self.set_tec(count)
        }
        Ok(())
    }

    fn pending(&self, ram: &[u8]) -> Result<Option<(u32, CanFrame)>, RegisterError> {
        if self.recovery.tx_inhibited() || self.tx.fill == 0 {
            return Ok(None);
        }
        if !self.queue() {
            return Ok(Some((self.tx.get, self.frame(ram, self.tx.get)?)));
        }
        let mut best = None;
        for i in 0..self.tx_size() {
            if self.regs[TXBRP] & (1 << i) != 0 {
                let frame = self.frame(ram, i)?;
                if best
                    .as_ref()
                    .is_none_or(|(_, f): &(u32, CanFrame)| f.id > frame.id)
                {
                    best = Some((i, frame))
                }
            }
        }
        Ok(best)
    }

    fn frame(&self, ram: &[u8], index: u32) -> Result<CanFrame, RegisterError> {
        let bytes = ram
            .get(element(self.regs[TXBC], self.regs[TXESC], index))
            .ok_or(Configuration)?;
        let id = u32::from_le_bytes(bytes[..4].try_into().map_err(|_| Configuration)?);
        let header = u32::from_le_bytes(bytes[4..8].try_into().map_err(|_| Configuration)?);
        if id & (3 << 29) != 0 || header & (1 << 23) != 0 {
            return Err(Configuration);
        }
        let fd = header & FDF != 0 && self.regs[CCCR] & FDOE != 0;
        let brs = fd && header & BRS != 0 && self.regs[CCCR] & BRSE != 0;
        let dlc = ((header >> 16) & 15) as usize;
        let len = if fd { LENGTHS[dlc] } else { dlc.min(8) };
        let mut data = bytes[8..].to_vec();
        data.resize(len, 0xcc);
        Ok(CanFrame {
            id: ((id >> 18) & 2047) as u16,
            data,
            fd,
            brs,
        })
    }

    fn success(&mut self, brs: bool) {
        if brs {
            self.regs[PSR] &= !0x700;
        } else {
            self.lec = Some(0);
        }
    }

    fn arbitrate(
        &mut self,
        ram: &mut [u8],
        peer: Option<&CanFrame>,
    ) -> Result<Option<CanFrame>, RegisterError> {
        let local = self.pending(ram)?;
        if let Some(other) = peer {
            if self.recovery_reg(0x44) & 0x18 != 8 {
                return Err(State);
            }
            if other.id > 2047
                || !LENGTHS.contains(&other.data.len())
                || (!other.fd && (other.brs || other.data.len() > 8))
                || (other.fd && self.regs[CCCR] & FDOE == 0)
            {
                return Err(Configuration);
            }
            if local.as_ref().is_some_and(|(_, f)| f.id == other.id) {
                return Err(Configuration);
            }
            if local.as_ref().is_none_or(|(_, f)| other.id < f.id) {
                self.receive(ram, other)?;
                return Ok(None);
            }
        }

        if let Some((index, frame)) = local {
            let mask = 1 << index;
            if self.queue() {
                if self.free_mask() == 0 {
                    self.tx.put = index;
                }
                self.tx.fill -= 1;
            } else {
                self.tx.release(index, self.tx_size()).ok_or(State)?;
            }
            self.set_tec((self.regs[ECR] & 255).saturating_sub(1));
            self.success(frame.brs);
            self.regs[TXBRP] &= !mask;
            self.regs[TXBTO] |= mask;
            if self.regs[TXBTIE] & mask != 0 {
                self.regs[IR] |= TC;
            }
            if self.tx.fill == 0 && !self.queue() {
                self.regs[IR] |= 1 << 11;
            }
            return Ok(Some(frame));
        }
        Ok(None)
    }

    fn filter(&self, ram: &[u8], id: u16) -> Result<Option<(usize, u32)>, RegisterError> {
        let config = self.regs[SIDFC];
        let base = (config & 0xfffc) as usize;
        let id = u32::from(id);
        for i in 0..config >> 16 {
            let start = base + 4 * i as usize;
            let bytes = ram.get(start..start + 4).ok_or(Configuration)?;
            let word = u32::from_le_bytes(bytes.try_into().map_err(|_| Configuration)?);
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

    fn receive(&mut self, ram: &mut [u8], frame: &CanFrame) -> Result<(), RegisterError> {
        if let Some((n, filter)) = self.filter(ram, frame.id)? {
            let size = self.rx_size(n);
            let fifo = &mut self.rx[n];
            if fifo.fill == size {
                self.regs[IR] |= 8 << (4 * n);
            } else {
                let config = self.regs[[RXF0C, RXF1C][n]];
                let range = element(config, self.regs[RXESC] >> (4 * n), fifo.put);
                let bytes = ram.get_mut(range).ok_or(Configuration)?;
                let dlc = LENGTHS
                    .iter()
                    .position(|&len| len == frame.data.len())
                    .ok_or(Configuration)? as u32;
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
                self.regs[IR] |= flags << (4 * n);
            }
        }
        self.success(frame.brs);
        if frame.fd {
            self.regs[PSR] = self.regs[PSR] & !0x1000 | 0x2000 | u32::from(frame.brs) << 12;
        }
        Ok(())
    }
}

/// Three independent buses with a single byte-addressed 10 KiB message RAM.
/// Register addresses are absolute. Bus numbers for external events are 1 through 3.
#[derive(Debug, Clone)]
pub struct FdcanBank {
    controllers: [Controller; 3],
    ram: [u8; RAM_SIZE],
    ccu: [u32; 6],
}

const CCU_RESET: [u32; 6] = [0x1114_1218, 4, 0x0203_ffff, 0, 0, 0];
impl Default for FdcanBank {
    fn default() -> Self {
        Self {
            controllers: Default::default(),
            ram: [0; RAM_SIZE],
            ccu: CCU_RESET,
        }
    }
}

fn controller(addr: u32) -> Result<(usize, usize), RegisterError> {
    let i = BASES
        .iter()
        .position(|&base| addr.wrapping_sub(base) < 256)
        .ok_or(Access)?;
    Ok((i, (addr as usize & 255) / 4))
}

fn bus_index(bus: u8) -> Result<usize, RegisterError> {
    if !(1..=3).contains(&bus) {
        return Err(Configuration);
    }
    Ok(usize::from(bus - 1))
}

impl FdcanBank {
    /// Read one aligned RAM, CCU or controller word. ECR and PSR consume indications.
    pub fn read32(&mut self, addr: u32) -> Result<u32, RegisterError> {
        if !addr.is_multiple_of(4) {
            return Err(Access);
        }
        match addr {
            RAM..=0x4000_d3ff => {
                let i = (addr - RAM) as usize;
                Ok(u32::from_le_bytes(
                    self.ram[i..i + 4].try_into().map_err(|_| Access)?,
                ))
            }
            0x4000_a800..=0x4000_a814 => Ok(self.ccu[(addr as usize & 31) / 4]),
            _ => {
                let (i, reg) = controller(addr)?;
                self.controllers[i].read(reg)
            }
        }
    }

    /// Write one word. Protected settings require INIT and CCE. The CCU records
    /// the divider and watchdog settings without simulating oscillator calibration.
    pub fn write32(&mut self, addr: u32, value: u32) -> Result<(), RegisterError> {
        if !addr.is_multiple_of(4) {
            return Err(Access);
        }
        match addr {
            RAM..=0x4000_d3ff => {
                let i = (addr - RAM) as usize;
                self.ram[i..i + 4].copy_from_slice(&value.to_le_bytes());
            }
            0x4000_a804 => {
                if value & !0x800f_ffdf != 0 {
                    return Err(Configuration);
                }
                if self.controllers[0].recovery_reg(0x18) != 3 {
                    return Err(State);
                }
                if value >> 31 == 0 {
                    self.ccu[1] = value;
                }
            }
            0x4000_a80c => self.ccu[3] = value & 0xffff,
            0x4000_a810 | 0x4000_a814 if value > 3 => return Err(Configuration),
            0x4000_a810 => self.ccu[4] &= !value,
            0x4000_a814 => self.ccu[5] = value,
            _ => {
                let (i, reg) = controller(addr)?;
                self.controllers[i].write(reg, value)?
            }
        }
        Ok(())
    }

    /// Supply sampled nominal bits for integration and bus-off recovery.
    pub fn observe_bits(
        &mut self,
        bus: u8,
        level: CanLevel,
        bits: u32,
    ) -> Result<(), RegisterError> {
        self.controllers[bus_index(bus)?].observe(level, bits);
        Ok(())
    }

    /// Inspect the FIFO head or the queue element with the lowest standard ID.
    /// Reject malformed or out-of-bounds message elements.
    pub fn pending(&self, bus: u8) -> Result<Option<CanFrame>, RegisterError> {
        Ok(self.controllers[bus_index(bus)?]
            .pending(&self.ram)?
            .map(|(_, frame)| frame))
    }

    /// Resolve an acknowledged frame against an optional peer. Return a local winner.
    /// Reject ties, invalid frames, invalid RAM layouts and unsynchronized reception.
    pub fn arbitrate(
        &mut self,
        bus: u8,
        peer: Option<&CanFrame>,
    ) -> Result<Option<CanFrame>, RegisterError> {
        self.controllers[bus_index(bus)?].arbitrate(&mut self.ram, peer)
    }

    /// Fail the next pending attempt with a nominal bit error. Requires a ready bus.
    pub fn tx_bit_error(&mut self, bus: u8) -> Result<(), RegisterError> {
        self.controllers[bus_index(bus)?].error(&self.ram)
    }

    /// Return enabled lines selected through IE, ILS and ILE.
    pub fn pending_irqs(&self) -> impl Iterator<Item = u16> + '_ {
        self.controllers.iter().zip(IRQS).flat_map(|(c, irqs)| {
            c.lines()
                .into_iter()
                .zip(irqs)
                .filter_map(|(high, irq)| high.then_some(irq))
        })
    }
}
