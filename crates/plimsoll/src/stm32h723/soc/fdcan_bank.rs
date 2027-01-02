//! Shared M_CAN RAM, FIFO/queue operation and CCU. RM0468 Rev 3 §§61.4–7.
//! Recovery uses the single-controller nominal-bit model.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

use super::{CanFrame, CanLevel, FdcanRecovery, RegisterError};
use RegisterError::{Access, Configuration, State};
use core::cmp::Ordering;
use core::ops::Range;

pub(super) const IRQS: [[u16; 2]; 3] = [[19, 21], [20, 22], [159, 160]];
const QUEUE: u32 = 1 << 30;
const RAM: u32 = 0x4000_ac00;
const RAM_SIZE: usize = 0x2800;
const RAM_END: u32 = RAM + RAM_SIZE as u32 - 1;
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
// RM0468 Rev 3 §61.5.21 & verified on STM32H723VG Rev Z: XIDAM is at 0x90 (0x8c is reserved;
// ST's STM32H723 SVD erroneously lists 0x8c).
const XIDAM: usize = 0x90 / 4;
const HPMS: usize = 0x94 / 4;
const NDAT1: usize = 0x98 / 4;
const NDAT2: usize = 0x9c / 4;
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
const TXBCR: usize = 0xd4 / 4;
const TXBTO: usize = 0xd8 / 4;
const TXBCF: usize = 0xdc / 4;
const TXBTIE: usize = 0xe0 / 4;
const TXBCIE: usize = 0xe4 / 4;
const TXEFC: usize = 0xf0 / 4;

const HPM: u32 = 1 << 8;
const TC: u32 = 1 << 9;
const TCF: u32 = 1 << 10;
const TFE: u32 = 1 << 11;
const DRX: u32 = 1 << 19;
const ELO: u32 = 1 << 22;
const PEA: u32 = 1 << 27;
const EP: u32 = 1 << 5;
const EW: u32 = 1 << 6;
const BO: u32 = 1 << 7;
const ERROR_STATUS: u32 = EP | EW | BO;
const MON: u32 = 1 << 5;
const DAR: u32 = 1 << 6;
const TEST_MODE: u32 = 1 << 7;
const FDOE: u32 = 1 << 8;
const BRSE: u32 = 1 << 9;
const LBCK: u32 = 1 << 4;
const STD_ID_MASK: u32 = 0x7ff;
const EXT_ID_MASK: u32 = 0x1fff_ffff;
const RTR: u32 = 1 << 29;
const XTD: u32 = 1 << 30;
const FDF: u32 = 1 << 21;
const BRS: u32 = 1 << 20;
const LENGTHS: [usize; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 12, 16, 20, 24, 32, 48, 64];

/// An identifier in CAN wire arbitration order (ISO 11898-1:2015 §§10.9.7–8).
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub enum CanId {
    /// An 11-bit identifier.
    Standard(u16),
    /// A 29-bit identifier.
    Extended(u32),
}

impl CanId {
    fn arbitration_key(self) -> (u32, bool, u32) {
        match self {
            Self::Standard(id) => (u32::from(id), false, 0),
            Self::Extended(id) => (id >> 18, true, id & 0x3_ffff),
        }
    }

    fn valid(self) -> bool {
        match self {
            Self::Standard(id) => u32::from(id) <= STD_ID_MASK,
            Self::Extended(id) => id <= EXT_ID_MASK,
        }
    }

    fn ram_word(self) -> u32 {
        match self {
            Self::Standard(id) => u32::from(id) << 18,
            Self::Extended(id) => XTD | id,
        }
    }
}

impl Ord for CanId {
    fn cmp(&self, other: &Self) -> Ordering {
        self.arbitration_key().cmp(&other.arbitration_key())
    }
}

impl PartialOrd for CanId {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A complete CAN data frame at an atomic arbitration boundary.
#[derive(Debug, Clone, Eq, PartialEq)]
pub struct WireFrame {
    /// The standard or extended arbitration identifier.
    pub id: CanId,
    /// The payload, with a length representable by the frame format's DLC.
    pub data: Vec<u8>,
    /// Whether the frame uses CAN FD format.
    pub fdf: bool,
    /// Whether the frame switches bit rates for the data phase.
    pub brs: bool,
}

impl WireFrame {
    fn validate(&self) -> Result<(), RegisterError> {
        if self.id.valid()
            && matches!(self.data.len(), 0..=8 | 12 | 16 | 20 | 24 | 32 | 48 | 64)
            && (self.fdf || (!self.brs && self.data.len() <= 8))
        {
            Ok(())
        } else {
            Err(Configuration)
        }
    }
}

impl From<CanFrame> for WireFrame {
    fn from(frame: CanFrame) -> Self {
        Self {
            id: CanId::Standard(frame.id),
            data: frame.data,
            fdf: frame.fd,
            brs: frame.brs,
        }
    }
}

impl TryFrom<WireFrame> for CanFrame {
    type Error = RegisterError;

    fn try_from(frame: WireFrame) -> Result<Self, Self::Error> {
        frame.validate()?;
        let CanId::Standard(id) = frame.id else {
            return Err(Configuration);
        };
        Ok(Self {
            id,
            data: frame.data,
            fd: frame.fdf,
            brs: frame.brs,
        })
    }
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
        let next = self.put + 1;
        self.put = if next >= size { 0 } else { next };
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

fn element(config: u32, esc: u32, index: u32) -> Range<usize> {
    let stride = 8u16 + [8, 12, 16, 20, 24, 32, 48, 64][(esc & 7) as usize];
    let offset = usize::from((index as u16).wrapping_mul(stride));
    let start = (config & 0xfffc) as usize + offset;
    start..start + usize::from(stride)
}

fn slot_mask(size: u32) -> u32 {
    ((1u64 << size) - 1) as u32
}

#[derive(Clone, Copy)]
enum RxStorage {
    Discard,
    Fifo(usize),
    Dedicated(u32),
}

#[derive(Clone, Copy)]
struct RxFilter {
    storage: RxStorage,
    header: u32,
    priority: Option<u32>,
}

impl RxFilter {
    const REJECT: Self = Self {
        storage: RxStorage::Discard,
        header: 0,
        priority: None,
    };
}

#[derive(Clone, Debug)]
struct Controller {
    recovery: FdcanRecovery,
    regs: [u32; 64],
    rx: [Fifo; 2],
    tx: Fifo,
    lec: Option<u32>,
    rec: u8,
    recovery_bits: u32,
}

impl Default for Controller {
    fn default() -> Self {
        let mut regs = [0; 64];
        regs[0] = 0x3214_1218;
        regs[1] = 0x8765_4321;
        regs[DBTP] = 0xa33;
        regs[PSR] = 0x700;
        regs[XIDAM] = EXT_ID_MASK;
        Self {
            regs,
            recovery: FdcanRecovery::default(),
            rx: Default::default(),
            tx: Fifo::default(),
            lec: None,
            rec: 0,
            recovery_bits: 0,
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
        self.regs[IR] | (self.recovery_reg(0x50) & !(ERROR_STATUS << 18))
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

    fn dedicated(&self) -> u32 {
        self.regs[TXBC] >> 16 & 63
    }

    fn queue(&self) -> bool {
        self.regs[TXBC] & QUEUE != 0
    }

    fn rx_size(&self, n: usize) -> u32 {
        self.regs[[RXF0C, RXF1C][n]] >> 16 & 127
    }

    fn read(&mut self, reg: usize) -> Result<u32, RegisterError> {
        Ok(match reg {
            CCCR | NBTP => self.recovery.read32(reg as u32 * 4)? | self.regs[reg],
            IR => self.flags(),
            PSR => {
                let extra = core::mem::replace(&mut self.regs[PSR], 0x700);
                let psr = self.recovery.read32(0x44)?;
                psr & 0x18 | extra | self.error_state(psr & BO) | self.lec.take().unwrap_or(psr & 7)
            }
            ECR => {
                let rec = if self.recovery_reg(0x44) & BO != 0 && self.recovery_reg(0x18) & 1 == 0 {
                    (self.recovery_bits / 11).min(127) << 8
                } else {
                    u32::from(self.rec.min(127)) << 8 | u32::from(self.rec >= 128) << 15
                };
                let old = self.regs[ECR];
                self.regs[ECR] &= 255;
                old | rec
            }
            TXFQS if self.queue() && self.tx_size() != 0 => {
                let mask = self.fifo_free_mask();
                if mask == 0 {
                    1 << 21
                } else {
                    (self.tx.put + self.dedicated()) << 16
                }
            }
            0 | 1 | DBTP | TEST | TSCC | TSCV | TDCR | IE | ILS | ILE | GFC | SIDFC | XIDFC
            | XIDAM | HPMS | NDAT1 | NDAT2 | RXF0C | RXF0A | RXBC | RXF1C | RXF1A | RXESC
            | TXBC | TXESC | TXBRP | TXBTO | TXBCF | TXBTIE | TXBCIE | TXEFC => self.regs[reg],
            TXBAR | TXBCR => 0,
            TXFQS if self.tx_size() == 0 => 0,
            TXFQS => {
                let free = self.tx_size() - self.tx.fill;
                free | (self.tx.get + self.dedicated()) << 8
                    | (self.tx.put + self.dedicated()) << 16
                    | u32::from(free == 0) << 21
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

    fn fifo_free_mask(&self) -> u32 {
        slot_mask(self.tx_size()) & !(u64::from(self.regs[TXBRP]) >> self.dedicated()) as u32
    }

    fn write(&mut self, reg: usize, value: u32) -> Result<(), RegisterError> {
        let config = self.recovery_reg(0x18) & 2 != 0;
        match reg {
            CCCR => {
                let modes = DAR | FDOE | BRSE | MON | TEST_MODE;
                if value & !(modes | 3) != 0 {
                    return Err(Configuration);
                }
                if !config
                    && (value & (DAR | FDOE | BRSE | TEST_MODE)
                        != self.regs[CCCR] & (DAR | FDOE | BRSE | TEST_MODE)
                        || value & MON & !self.regs[CCCR] != 0)
                {
                    return Err(State);
                }
                self.recovery.write32(0x18, value & 3)?;
                self.regs[CCCR] = value & modes;
                if value & TEST_MODE == 0 {
                    self.regs[TEST] = 0;
                }
                if !config && self.recovery_reg(0x18) & 2 != 0 {
                    self.tx = Fifo::default();
                    self.rx = Default::default();
                    self.regs[HPMS] = 0;
                    self.regs[TXBRP] = 0;
                    self.regs[TXBTO] = 0;
                    self.regs[TXBCF] = 0;
                }
            }
            NBTP => self.recovery.write32(0x1c, value)?,
            IR => {
                self.recovery.write32(0x50, value)?;
                self.regs[IR] &= !value;
            }
            IE | ILS if value >> 30 == 0 => self.regs[reg] = value,
            ILE if value <= 3 => self.regs[reg] = value,
            TXBTIE | TXBCIE => self.regs[reg] = value,
            NDAT1 | NDAT2 => self.regs[reg] &= !value,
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
                // RM0468 §61.4.2 (verified on STM32H723VG Rev Z): pure Bus Monitoring mode
                // (MON = 1 without internal loopback) inhibits TXBAR from arming TXBRP.
                if self.regs[CCCR] & MON != 0 && !self.internal_loopback() {
                    return Ok(());
                }
                let size = self.tx_size();
                let dedicated = self.dedicated();
                let add = value & slot_mask(dedicated + size) & !self.regs[TXBRP];
                let fifo_add = (u64::from(add) >> dedicated) as u32;
                let mut put = self.tx.put;
                let mut remaining = fifo_add;
                while !self.queue() && remaining != 0 {
                    if remaining & (1 << put) == 0 {
                        return Err(State);
                    }
                    remaining &= !(1 << put);
                    put = (put + 1) % size;
                }
                self.regs[TXBRP] |= add;
                self.regs[TXBTO] &= !add;
                self.regs[TXBCF] &= !add;
                // §61.4.2. The queue put index cycles past requested slots.
                if self.queue() && self.fifo_free_mask() != 0 {
                    while self.fifo_free_mask() & (1 << put) == 0 {
                        put = (put + 1) % size;
                    }
                }
                self.tx.put = put;
                self.tx.fill += fifo_add.count_ones();
            }
            TXBCR => {
                if config {
                    return Err(State);
                }
                let cancel = value & self.regs[TXBRP];
                if cancel != 0 {
                    let dedicated = self.dedicated();
                    let size = self.tx_size();
                    let fifo_cancel = (u64::from(cancel) >> dedicated) as u32;
                    self.regs[TXBRP] &= !cancel;
                    self.regs[TXBCF] |= cancel;
                    if fifo_cancel != 0 && size != 0 {
                        self.tx.fill = self.tx.fill.saturating_sub(fifo_cancel.count_ones());
                        if self.queue() {
                            if self.fifo_free_mask() != 0 {
                                let first = fifo_cancel.trailing_zeros();
                                self.tx.put = first;
                            }
                        } else if self.tx.fill == 0 {
                            self.tx.get = self.tx.put;
                            self.regs[IR] |= TFE;
                        } else {
                            let pending_fifo = (u64::from(self.regs[TXBRP]) >> dedicated) as u32;
                            while pending_fifo & (1 << self.tx.get) == 0 {
                                self.tx.get = (self.tx.get + 1) % size;
                            }
                        }
                    }
                    if cancel & self.regs[TXBCIE] != 0 {
                        self.regs[IR] |= TCF;
                    }
                }
            }
            IE | ILS | ILE => return Err(Configuration),
            _ => {
                let valid = match reg {
                    TEST => value == 0 || (self.regs[CCCR] & TEST_MODE != 0 && value == LBCK),
                    DBTP => value & !0x9f_1fff == 0 && value & 15 <= (value >> 4) & 15,
                    TDCR => value & !0x7f7f == 0,
                    TSCC => value <= 1,
                    GFC => value <= 63,
                    SIDFC => value & 0xff00_0003 == 0 && value >> 16 <= 128,
                    XIDFC => value & 0xff80_0003 == 0 && value >> 16 <= 64,
                    XIDAM => value <= EXT_ID_MASK,
                    RXF0C | RXF1C => {
                        value & 0x8080_0003 == 0 && (value >> 16) & 127 <= 64 && value >> 24 <= 64
                    }
                    RXBC => value & !0xfffc == 0,
                    RXESC => value & !0x777 == 0,
                    TXBC => {
                        value & 0x80c0_0003 == 0
                            && ((value >> 16) & 63) + ((value >> 24) & 63) <= 32
                    }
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
        let old = self.error_state(self.recovery_reg(0x44) & BO);
        if old & BO != 0 && self.recovery_reg(0x18) & 1 == 0 {
            self.recovery_bits = match level {
                CanLevel::Recessive => self.recovery_bits.saturating_add(bits),
                CanLevel::Dominant if bits != 0 => self.recovery_bits / 11 * 11,
                CanLevel::Dominant => self.recovery_bits,
            };
        }
        self.recovery.observe_bits(level, bits);
        if old & BO != 0 && self.recovery_reg(0x44) & BO == 0 {
            self.regs[ECR] &= !255;
            self.rec = 0;
            self.recovery_bits = 0;
            self.latch_status_changes(old);
        }
    }

    fn listening(&self) -> bool {
        self.recovery_reg(0x44) & 0x18 == 8
    }

    fn active(&self) -> bool {
        self.listening() && self.regs[CCCR] & MON == 0
    }

    fn tec(&self) -> u32 {
        self.regs[ECR] & 255
    }

    fn error_state(&self, bus_off: u32) -> u32 {
        let count = self.tec().max(u32::from(self.rec));
        bus_off | (u32::from(count >= 128) * EP) | (u32::from(count >= 96) * EW)
    }

    fn latch_status_changes(&mut self, old: u32) {
        self.regs[IR] |= (old ^ self.error_state(self.recovery_reg(0x44) & BO)) << 18;
    }

    fn set_error_counts(&mut self, tec: u32, rec: u8) {
        let old = self.error_state(self.recovery_reg(0x44) & BO);
        self.regs[ECR] = (self.regs[ECR] & !255) | tec;
        self.rec = rec;
        self.latch_status_changes(old);
    }

    fn log_error(&mut self, lec: u32, counter_incremented: bool) {
        self.regs[IR] |= PEA;
        self.lec = Some(lec);
        if counter_incremented {
            if self.regs[ECR] >> 16 == 255 {
                self.regs[IR] |= ELO;
            } else {
                self.regs[ECR] += 1 << 16;
            }
        }
    }

    fn tx_error(&mut self, ack: bool) -> Result<(), RegisterError> {
        let tec = self.tec();
        // ISO 11898-1:2015 §12.1.4.2. A missing ACK on an otherwise idle
        // bus does not increase TEC once the transmitter is error passive.
        let count = if ack {
            tec.max((tec + 8).min(128))
        } else {
            tec + 8
        };
        if count > 255 {
            let old = self.error_state(0);
            self.recovery.inject_bus_off()?;
            self.regs[ECR] |= 255;
            self.latch_status_changes(old);
        } else {
            self.set_error_counts(count, self.rec);
        }
        self.log_error(if ack { 3 } else { 5 }, count != tec);
        Ok(())
    }

    fn rx_error(&mut self, severe: bool) -> Result<(), RegisterError> {
        if !self.listening() {
            return Err(State);
        }
        let count = self.rec.saturating_add(if severe { 8 } else { 1 });
        self.log_error(if severe { 5 } else { 1 }, count != self.rec);
        self.set_error_counts(self.tec(), count);
        Ok(())
    }

    fn internal_loopback(&self) -> bool {
        self.regs[CCCR] & (MON | TEST_MODE) == (MON | TEST_MODE) && self.regs[TEST] & LBCK != 0
    }

    fn pending(&self, ram: &[u8]) -> Result<Option<(u32, WireFrame)>, RegisterError> {
        if self.recovery.tx_inhibited() || (self.regs[CCCR] & MON != 0 && !self.internal_loopback())
        {
            return Ok(None);
        }
        let dedicated = self.dedicated();
        let mask = if self.queue() {
            self.regs[TXBRP]
        } else {
            let head = if self.tx.fill == 0 {
                0
            } else {
                1 << (self.tx.get + dedicated)
            };
            self.regs[TXBRP] & (head | slot_mask(dedicated))
        };
        if mask == 0 {
            return Ok(None);
        }
        if mask.is_power_of_two() {
            let index = mask.trailing_zeros();
            return Ok(Some((index, self.frame(ram, index)?)));
        }
        let mut best = None;
        let mut pending = mask;
        while pending != 0 {
            let index = pending.trailing_zeros();
            pending &= pending - 1;
            let frame = self.frame(ram, index)?;
            if best
                .as_ref()
                .is_none_or(|(_, other): &(u32, WireFrame)| frame.id < other.id)
            {
                best = Some((index, frame));
            }
        }
        Ok(best)
    }

    fn pending_id(&self, ram: &[u8]) -> Result<Option<(u32, CanId)>, RegisterError> {
        if !self.active() {
            return Ok(None);
        }
        let dedicated = self.dedicated();
        let mask = if self.queue() {
            self.regs[TXBRP]
        } else {
            let head = if self.tx.fill == 0 {
                0
            } else {
                1 << (self.tx.get + dedicated)
            };
            self.regs[TXBRP] & (head | slot_mask(dedicated))
        };
        if mask == 0 {
            return Ok(None);
        }
        if mask.is_power_of_two() {
            let index = mask.trailing_zeros();
            return Ok(Some((index, self.frame_id(ram, index)?)));
        }
        let mut best: Option<(u32, CanId)> = None;
        let mut pending = mask;
        while pending != 0 {
            let index = pending.trailing_zeros();
            pending &= pending - 1;
            let id = self.frame_id(ram, index)?;
            if best.is_none_or(|(_, other)| id < other) {
                best = Some((index, id));
            }
        }
        Ok(best)
    }

    fn frame_id(&self, ram: &[u8], index: u32) -> Result<CanId, RegisterError> {
        let range = element(self.regs[TXBC], self.regs[TXESC], index);
        if range.end > ram.len() || range.len() < 8 {
            return Err(Configuration);
        }
        let start = range.start;
        let id = u32::from_le_bytes([ram[start], ram[start + 1], ram[start + 2], ram[start + 3]]);
        let header = u32::from_le_bytes([
            ram[start + 4],
            ram[start + 5],
            ram[start + 6],
            ram[start + 7],
        ]);
        if id & RTR != 0 || header & (1 << 23) != 0 {
            return Err(Configuration);
        }
        Ok(if id & XTD == 0 {
            CanId::Standard(((id >> 18) & STD_ID_MASK) as u16)
        } else {
            CanId::Extended(id & EXT_ID_MASK)
        })
    }

    fn frame(&self, ram: &[u8], index: u32) -> Result<WireFrame, RegisterError> {
        let range = element(self.regs[TXBC], self.regs[TXESC], index);
        if range.end > ram.len() || range.len() < 8 {
            return Err(Configuration);
        }
        let start = range.start;
        let id = u32::from_le_bytes([ram[start], ram[start + 1], ram[start + 2], ram[start + 3]]);
        let header = u32::from_le_bytes([
            ram[start + 4],
            ram[start + 5],
            ram[start + 6],
            ram[start + 7],
        ]);
        if id & RTR != 0 || header & (1 << 23) != 0 {
            return Err(Configuration);
        }
        let fdf = header & FDF != 0 && self.regs[CCCR] & FDOE != 0;
        let brs = fdf && header & BRS != 0 && self.regs[CCCR] & BRSE != 0;
        let dlc = ((header >> 16) & 15) as usize;
        let len = if fdf { LENGTHS[dlc] } else { dlc.min(8) };
        let data = if len == 0 {
            Vec::new()
        } else {
            let copied = len.min(range.len() - 8);
            let mut data = ram[start + 8..start + 8 + copied].to_vec();
            if fdf && len > copied {
                data.resize(len, 0xcc);
            }
            data
        };
        Ok(WireFrame {
            id: if id & XTD == 0 {
                CanId::Standard(((id >> 18) & STD_ID_MASK) as u16)
            } else {
                CanId::Extended(id & EXT_ID_MASK)
            },
            data,
            fdf,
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

    fn complete_tx(&mut self, index: u32, frame: &WireFrame) {
        let mask = 1 << index;
        if let Some(slot) = index.checked_sub(self.dedicated()) {
            let size = self.tx_size();
            if self.queue() {
                if self.fifo_free_mask() == 0 {
                    self.tx.put = slot;
                }
            } else {
                let next = slot + 1;
                self.tx.get = if next >= size { 0 } else { next };
                if self.tx.fill == 1 {
                    self.regs[IR] |= TFE;
                }
            }
            self.tx.fill -= 1;
        }
        self.set_error_counts(self.tec().saturating_sub(1), self.rec);
        self.success(frame.brs);
        self.regs[TXBRP] &= !mask;
        self.regs[TXBTO] |= mask;
        if self.regs[TXBTIE] & mask != 0 {
            self.regs[IR] |= TC;
        }
    }

    fn arbitrate(
        &mut self,
        ram: &mut [u8],
        peer: Option<&WireFrame>,
        standard_only: bool,
    ) -> Result<Option<WireFrame>, RegisterError> {
        let local = self.pending(ram)?;
        if let Some(other) = peer {
            if !self.listening() {
                return Err(State);
            }
            other.validate()?;
            if (other.fdf && self.regs[CCCR] & FDOE == 0)
                || local.as_ref().is_some_and(|(_, f)| f.id == other.id)
            {
                return Err(Configuration);
            }
            if local.as_ref().is_none_or(|(_, f)| other.id < f.id) {
                let filter = self.prepare_rx(ram, other.id, false)?;
                self.receive(ram, other, filter, None);
                return Ok(None);
            }
        }
        if let Some((index, frame)) = local {
            if standard_only && matches!(frame.id, CanId::Extended(_)) {
                return Err(Configuration);
            }
            self.complete_tx(index, &frame);
            return Ok(Some(frame));
        }
        Ok(None)
    }

    // RM0468 Rev 3 §§61.4.21–22 and 61.5.19–25. Return the first enabled match.
    fn filter(&self, ram: &[u8], id: CanId, remote: bool) -> Result<RxFilter, RegisterError> {
        let extended = matches!(id, CanId::Extended(_));
        let (config, raw, mask, stride, remote_reject, nonmatching_shift) = match id {
            CanId::Standard(id) => (self.regs[SIDFC], u32::from(id), STD_ID_MASK, 4, 2, 4),
            CanId::Extended(id) => (self.regs[XIDFC], id, self.regs[XIDAM], 8, 1, 2),
        };
        if remote && self.regs[GFC] & remote_reject != 0 {
            return Ok(RxFilter::REJECT);
        }
        let base = (config & 0xfffc) as usize;
        for i in 0..config >> 16 {
            let start = base + stride * i as usize;
            let bytes = ram.get(start..start + stride).ok_or(Configuration)?;
            let first = u32::from_le_bytes(bytes[..4].try_into().map_err(|_| Configuration)?);
            let (action, kind, a, b) = if extended {
                let second = u32::from_le_bytes(bytes[4..].try_into().map_err(|_| Configuration)?);
                (
                    first >> 29,
                    second >> 30,
                    first & EXT_ID_MASK,
                    second & EXT_ID_MASK,
                )
            } else {
                (
                    first >> 27 & 7,
                    first >> 30,
                    first >> 16 & STD_ID_MASK,
                    first & STD_ID_MASK,
                )
            };
            let masked = raw & mask;
            if action == 7 {
                if masked != a {
                    continue;
                }
                if b & 0x600 != 0 {
                    return Err(Configuration);
                }
                let index = b & 63;
                if self.regs[NDAT1 + (index / 32) as usize] & (1 << (index % 32)) == 0 {
                    return Ok(RxFilter {
                        storage: RxStorage::Dedicated(index),
                        header: i << 24,
                        priority: None,
                    });
                }
                continue;
            }
            let matches = match kind {
                0 => (a..=b).contains(&masked),
                1 => masked == a || masked == b,
                2 => (a ^ masked) & b == 0,
                _ => extended && (a..=b).contains(&raw),
            };
            if action == 0 || !matches {
                continue;
            }
            let storage = match action {
                1 | 5 => RxStorage::Fifo(0),
                2 | 6 => RxStorage::Fifo(1),
                _ => RxStorage::Discard,
            };
            return Ok(RxFilter {
                storage,
                header: i << 24,
                priority: (action >= 4).then_some(u32::from(extended) << 15 | i << 8),
            });
        }
        let fifo = (self.regs[GFC] >> nonmatching_shift) & 3;
        Ok(if fifo < 2 {
            RxFilter {
                storage: RxStorage::Fifo(fifo as usize),
                header: 1 << 31,
                priority: None,
            }
        } else {
            RxFilter::REJECT
        })
    }

    fn rx_element(&self, storage: RxStorage) -> Option<Range<usize>> {
        match storage {
            RxStorage::Fifo(n) if self.rx[n].fill < self.rx_size(n) => Some(element(
                self.regs[[RXF0C, RXF1C][n]],
                self.regs[RXESC] >> (4 * n),
                self.rx[n].put,
            )),
            RxStorage::Dedicated(index) => {
                Some(element(self.regs[RXBC], self.regs[RXESC] >> 8, index))
            }
            _ => None,
        }
    }

    fn prepare_rx(&self, ram: &[u8], id: CanId, remote: bool) -> Result<RxFilter, RegisterError> {
        let filter = self.filter(ram, id, remote)?;
        if self
            .rx_element(filter.storage)
            .is_some_and(|range| range.end > ram.len())
        {
            return Err(Configuration);
        }
        Ok(filter)
    }

    fn receive(
        &mut self,
        ram: &mut [u8],
        frame: &WireFrame,
        filter: RxFilter,
        remote_dlc: Option<u8>,
    ) {
        if let Some(range) = self.rx_element(filter.storage) {
            let start = range.start;
            let dlc = remote_dlc.map_or_else(
                || match frame.data.len() {
                    0..=8 => frame.data.len() as u32,
                    12 => 9,
                    16 => 10,
                    20 => 11,
                    24 => 12,
                    32 => 13,
                    48 => 14,
                    64 => 15,
                    _ => unreachable!("valid DLC"),
                },
                u32::from,
            );
            let header = filter.header
                | dlc << 16
                | u32::from(frame.fdf) << 21
                | u32::from(frame.brs) << 20
                | self.regs[TSCV];
            let id = frame.id.ram_word() | (u32::from(remote_dlc.is_some()) * RTR);
            let id_bytes = id.to_le_bytes();
            ram[start] = id_bytes[0];
            ram[start + 1] = id_bytes[1];
            ram[start + 2] = id_bytes[2];
            ram[start + 3] = id_bytes[3];
            let hdr_bytes = header.to_le_bytes();
            ram[start + 4] = hdr_bytes[0];
            ram[start + 5] = hdr_bytes[1];
            ram[start + 6] = hdr_bytes[2];
            ram[start + 7] = hdr_bytes[3];
            if !frame.data.is_empty() {
                let len = frame.data.len().min(range.len() - 8);
                for (i, &byte) in frame.data[..len].iter().enumerate() {
                    ram[start + 8 + i] = byte;
                }
            }
        }

        let mut priority_status = 0;
        match filter.storage {
            RxStorage::Fifo(n) => {
                let size = self.rx_size(n);
                let fifo = &mut self.rx[n];
                if fifo.fill == size {
                    priority_status = 1 << 6;
                    self.regs[IR] |= 8 << (4 * n);
                } else {
                    priority_status = ((2 + n as u32) << 6) | fifo.put;
                    fifo.push(size);
                    let watermark = fifo.fill == self.regs[[RXF0C, RXF1C][n]] >> 24;
                    let flags = 1 | u32::from(watermark) << 1 | u32::from(fifo.fill == size) << 2;
                    self.regs[IR] |= flags << (4 * n);
                }
            }
            RxStorage::Dedicated(index) => {
                self.regs[NDAT1 + (index / 32) as usize] |= 1 << (index % 32);
                self.regs[IR] |= DRX;
            }
            RxStorage::Discard => {}
        }
        if let Some(priority) = filter.priority {
            self.regs[HPMS] = priority | priority_status;
            self.regs[IR] |= HPM;
        }

        self.set_error_counts(self.tec(), self.rec.saturating_sub(1));
        self.success(frame.brs);
        if frame.fdf {
            self.regs[PSR] = self.regs[PSR] & !0x1000 | 0x2000 | u32::from(frame.brs) << 12;
        }
    }
}

/// Three independent buses with a single byte-addressed message RAM of `RAM_BYTES` bytes.
/// Register addresses are absolute. Bus numbers for external events are 1 through 3.
#[derive(Debug, Clone)]
pub struct FdcanCluster<const RAM_BYTES: usize> {
    controllers: [Controller; 3],
    ram: [u8; RAM_BYTES],
    ccu: [u32; 6],
}

/// Three independent buses sharing STM32H723's 10 KiB message RAM.
pub type FdcanBank = FdcanCluster<RAM_SIZE>;

const CCU_RESET: [u32; 6] = [0x1114_1218, 4, 0x0203_ffff, 0, 0, 0];
impl<const RAM_BYTES: usize> Default for FdcanCluster<RAM_BYTES> {
    fn default() -> Self {
        Self {
            controllers: Default::default(),
            ram: [0; RAM_BYTES],
            ccu: CCU_RESET,
        }
    }
}

fn controller(addr: u32) -> Result<(usize, usize), RegisterError> {
    let i = match addr {
        0x4000_a000..=0x4000_a0ff => 0,
        0x4000_a400..=0x4000_a4ff => 1,
        0x4000_d400..=0x4000_d4ff => 2,
        _ => return Err(Access),
    };
    Ok((i, (addr as usize & 255) / 4))
}

fn bus_index(bus: u8) -> Result<usize, RegisterError> {
    if !(1..=3).contains(&bus) {
        return Err(Configuration);
    }
    Ok(usize::from(bus - 1))
}

fn doubleword(addr: u32, ram_bytes: usize) -> Result<Range<usize>, RegisterError> {
    if !addr.is_multiple_of(8) || ram_bytes < 8 || addr < RAM {
        return Err(Access);
    }
    let start = (addr - RAM) as usize;
    if start > ram_bytes - 8 {
        return Err(Access);
    }
    Ok(start..start + 8)
}

impl<const RAM_BYTES: usize> FdcanCluster<RAM_BYTES> {
    /// Read one aligned RAM, CCU or controller word. ECR and PSR consume indications.
    pub fn read32(&mut self, addr: u32) -> Result<u32, RegisterError> {
        if !addr.is_multiple_of(4) {
            return Err(Access);
        }
        match addr {
            RAM..=RAM_END => {
                let i = (addr - RAM) as usize;
                if i + 4 > RAM_BYTES {
                    return Err(Access);
                }
                Ok(u32::from_le_bytes([
                    self.ram[i],
                    self.ram[i + 1],
                    self.ram[i + 2],
                    self.ram[i + 3],
                ]))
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
            RAM..=RAM_END => {
                let i = (addr - RAM) as usize;
                if i + 4 > RAM_BYTES {
                    return Err(Access);
                }
                let b = value.to_le_bytes();
                self.ram[i] = b[0];
                self.ram[i + 1] = b[1];
                self.ram[i + 2] = b[2];
                self.ram[i + 3] = b[3];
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

    /// Read one aligned little-endian doubleword from message RAM.
    pub fn read64(&self, addr: u32) -> Result<u64, RegisterError> {
        let range = doubleword(addr, RAM_BYTES)?;
        Ok(u64::from_le_bytes(
            self.ram[range].try_into().map_err(|_| Access)?,
        ))
    }

    /// Write one aligned little-endian doubleword to message RAM.
    pub fn write64(&mut self, addr: u32, value: u64) -> Result<(), RegisterError> {
        self.ram[doubleword(addr, RAM_BYTES)?].copy_from_slice(&value.to_le_bytes());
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

    /// Inspect the offered transmission through the standard-frame interface.
    /// Reject malformed or out-of-bounds message elements and extended identifiers.
    pub fn pending(&self, bus: u8) -> Result<Option<CanFrame>, RegisterError> {
        self.controllers[bus_index(bus)?]
            .pending(&self.ram)?
            .map(|(_, frame)| CanFrame::try_from(frame))
            .transpose()
    }

    /// Resolve an acknowledged standard frame against an optional peer. Return a local winner.
    /// Reject ties, invalid frames, invalid RAM layouts and unsynchronized reception.
    pub fn arbitrate(
        &mut self,
        bus: u8,
        peer: Option<&CanFrame>,
    ) -> Result<Option<CanFrame>, RegisterError> {
        let peer = peer.cloned().map(WireFrame::from);
        self.controllers[bus_index(bus)?]
            .arbitrate(&mut self.ram, peer.as_ref(), true)?
            .map(CanFrame::try_from)
            .transpose()
    }

    /// Advance internal loopback (RM0468 §61.4.2: `CCCR.TEST = 1`, `TEST.LBCK = 1`,
    /// `CCCR.MON = 1`) for one bus, delivering the highest-priority pending TX frame back
    /// into its own RX filters. Returns `Ok(true)` when a frame was delivered.
    pub fn pump_loopback(&mut self, bus: u8) -> Result<bool, RegisterError> {
        let ctrl = &mut self.controllers[bus_index(bus)?];
        if !ctrl.internal_loopback() || ctrl.recovery_reg(0x18) & 1 != 0 {
            return Ok(false);
        }
        if !ctrl.listening() {
            ctrl.observe(CanLevel::Recessive, 11);
        }
        let Some((index, frame)) = ctrl.pending(&self.ram)? else {
            return Ok(false);
        };
        let filter = ctrl.prepare_rx(&self.ram, frame.id, false)?;
        ctrl.complete_tx(index, &frame);
        ctrl.receive(&mut self.ram, &frame, filter, None);
        Ok(true)
    }

    /// Resolve an acknowledged standard or extended frame against an optional peer.
    /// Return the frame only when the local controller wins. Use [`CanBus`] to model ACK loss.
    pub fn arbitrate_wire(
        &mut self,
        bus: u8,
        peer: Option<WireFrame>,
    ) -> Result<Option<WireFrame>, RegisterError> {
        self.controllers[bus_index(bus)?].arbitrate(&mut self.ram, peer.as_ref(), false)
    }

    /// Deliver an already-arbitrated wire frame directly to an active controller's RX path
    /// without competing against its own pending TX buffers.
    /// Return `Ok(false)` when the controller is in INIT or not synchronized on the bus.
    pub fn receive_wire(&mut self, bus: u8, frame: &WireFrame) -> Result<bool, RegisterError> {
        frame.validate()?;
        let index = bus_index(bus)?;
        let controller = &self.controllers[index];
        if !controller.active() {
            return Ok(false);
        }
        let filter = controller.prepare_rx(&self.ram, frame.id, false)?;
        self.controllers[index].receive(&mut self.ram, frame, filter, None);
        Ok(true)
    }

    /// Receive an externally completed Classical CAN remote frame with its DLC.
    /// Acceptance follows GFC.RRFS or GFC.RRFE and the corresponding filter list.
    pub fn receive_remote(&mut self, bus: u8, id: CanId, dlc: u8) -> Result<(), RegisterError> {
        let controller = &mut self.controllers[bus_index(bus)?];
        if !controller.listening() {
            return Err(State);
        }
        if !id.valid() || dlc > 15 {
            return Err(Configuration);
        }
        let filter = controller.prepare_rx(&self.ram, id, true)?;
        let frame = WireFrame {
            id,
            data: Vec::new(),
            fdf: false,
            brs: false,
        };
        controller.receive(&mut self.ram, &frame, filter, Some(dlc));
        Ok(())
    }

    /// Fail the next pending attempt with a nominal bit error. Requires a ready bus.
    pub fn tx_bit_error(&mut self, bus: u8) -> Result<(), RegisterError> {
        self.tx_error(bus, false)
    }

    /// Fail the next pending attempt with an ACK error and leave the request armed.
    /// Repeated missing ACKs alone reach Error Passive and keep the controller on the bus.
    pub fn tx_ack_error(&mut self, bus: u8) -> Result<(), RegisterError> {
        self.tx_error(bus, true)
    }

    /// Whether the controller uses mixed dedicated TX buffers and TX FIFO (`NDTB > 0`,
    /// `TFQS > 0`, `TFQM = 0`), which triggers ES0491 Rev 9 §2.22.2 (consecutive TX FIFO
    /// frames can invert when a higher-priority dedicated buffer is also pending).
    pub fn mixed_tx_fifo_erratum_active(&self, bus: u8) -> Result<bool, RegisterError> {
        let c = &self.controllers[bus_index(bus)?];
        Ok(c.dedicated() > 0 && c.tx_size() > 0 && !c.queue())
    }

    /// Inject an ES0491 Rev 9 §2.22.3 DAR-mode arbitration loss on ID bits 0–1.
    /// Requires `CCCR.DAR = 1`, an active bus, and a pending TX buffer; returns the stuck
    /// buffer index while leaving `TXBRP` armed until firmware cancels it via `TXBCR`.
    pub fn inject_dar_arbitration_loss(&self, bus: u8) -> Result<u32, RegisterError> {
        let c = &self.controllers[bus_index(bus)?];
        if c.regs[CCCR] & DAR == 0 || !c.active() {
            return Err(State);
        }
        let Some((slot, _)) = c.pending_id(&self.ram)? else {
            return Err(State);
        };
        Ok(slot)
    }

    fn tx_error(&mut self, bus: u8, ack: bool) -> Result<(), RegisterError> {
        let controller = &mut self.controllers[bus_index(bus)?];
        controller.pending(&self.ram)?.ok_or(State)?;
        controller.tx_error(ack)
    }

    /// Supply a nominal receive error on a synchronized controller.
    /// A normal error adds one to REC and records a stuff error. A severe error
    /// adds eight and records a dominant bit error.
    pub fn rx_error(&mut self, bus: u8, severe: bool) -> Result<(), RegisterError> {
        self.controllers[bus_index(bus)?].rx_error(severe)
    }

    /// Test whether a controller is currently in Bus-Off without consuming PSR.LEC.
    pub fn bus_off(&self, bus: u8) -> Result<bool, RegisterError> {
        Ok(self.controllers[bus_index(bus)?].recovery_reg(0x44) & BO != 0)
    }

    /// Test whether a controller is synchronized and actively participating on the bus
    /// without consuming PSR.LEC.
    pub fn active(&self, bus: u8) -> Result<bool, RegisterError> {
        Ok(self.controllers[bus_index(bus)?].active())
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

/// An atomic arbitration opportunity shared by any number of CAN controllers.
///
/// Each entry selects one controller from its bank. Active controllers have integrated
/// onto the bus and are outside INIT, Bus-Off and bus monitoring mode.
#[derive(Debug)]
pub struct CanBus;

impl CanBus {
    /// Resolve the offered frames and deliver the winner to other active controllers.
    /// The first result field is the winning index in `nodes`, or `None` for the peer.
    /// A supplied peer can acknowledge a winning local frame. An unacknowledged attempt
    /// leaves the local request pending and returns `Ok(None)`.
    ///
    /// Duplicate offered IDs return [`RegisterError::State`]. Invalid frames and message
    /// RAM layouts fail before a successful transmission or reception is committed.
    pub fn arbitrate<const RAM_BYTES: usize>(
        nodes: &mut [(&mut FdcanCluster<RAM_BYTES>, u8)],
        external_peer: Option<WireFrame>,
    ) -> Result<Option<(Option<usize>, WireFrame)>, RegisterError> {
        match nodes {
            [(b0, u0), (b1, u1)] => Self::arbitrate_two((b0, *u0), (b1, *u1), external_peer),
            [(b0, u0), (b1, u1), (b2, u2)] => {
                Self::arbitrate_three((b0, *u0), (b1, *u1), (b2, *u2), external_peer)
            }
            _ => Self::arbitrate_heap(nodes, external_peer),
        }
    }

    /// Resolve one arbitration opportunity across two controllers without a slice of references.
    pub fn arbitrate_two<const RAM_BYTES: usize>(
        node0: (&mut FdcanCluster<RAM_BYTES>, u8),
        node1: (&mut FdcanCluster<RAM_BYTES>, u8),
        external_peer: Option<WireFrame>,
    ) -> Result<Option<(Option<usize>, WireFrame)>, RegisterError> {
        let (b0, u0) = node0;
        let (b1, u1) = node1;
        let peer_present = external_peer.is_some();
        let peer_id = if let Some(peer) = &external_peer {
            peer.validate()?;
            Some(peer.id)
        } else {
            None
        };
        let i0 = bus_index(u0)?;
        let a0 = b0.controllers[i0].active();
        let p0 = if a0 {
            b0.controllers[i0].pending_id(&b0.ram)?
        } else {
            None
        };
        let i1 = bus_index(u1)?;
        let a1 = b1.controllers[i1].active();
        let p1 = if a1 {
            b1.controllers[i1].pending_id(&b1.ram)?
        } else {
            None
        };

        let id0 = p0.map(|(_, id)| id);
        let id1 = p1.map(|(_, id)| id);
        if (peer_id.is_some() && (peer_id == id0 || peer_id == id1))
            || (id0.is_some() && id0 == id1)
        {
            return Err(State);
        }

        let mut best_id = peer_id;
        let mut sender: Option<(usize, u32)> = None;
        if let Some((slot, id)) = p0
            && best_id.is_none_or(|other| id < other)
        {
            best_id = Some(id);
            sender = Some((0, slot));
        }
        if let Some((slot, id)) = p1
            && best_id.is_none_or(|other| id < other)
        {
            best_id = Some(id);
            sender = Some((1, slot));
        }

        let Some(win_id) = best_id else {
            return Ok(None);
        };
        let listeners = usize::from(a0) + usize::from(a1);
        if let Some((node, _)) = sender
            && !peer_present
            && listeners == 1
        {
            if node == 0 {
                b0.controllers[i0].tx_error(true)?;
            } else {
                b1.controllers[i1].tx_error(true)?;
            }
            return Ok(None);
        }

        let sender_node = sender.map(|(node, _)| node);
        let rx0 = if a0 && sender_node != Some(0) {
            Some(b0.controllers[i0].prepare_rx(&b0.ram, win_id, false)?)
        } else {
            None
        };
        let rx1 = if a1 && sender_node != Some(1) {
            Some(b1.controllers[i1].prepare_rx(&b1.ram, win_id, false)?)
        } else {
            None
        };

        let frame = match sender {
            Some((0, slot)) => {
                let frame = b0.controllers[i0].frame(&b0.ram, slot)?;
                b0.controllers[i0].complete_tx(slot, &frame);
                if let Some(filter) = rx1 {
                    b1.controllers[i1].receive(&mut b1.ram, &frame, filter, None);
                }
                frame
            }
            Some((1, slot)) => {
                let frame = b1.controllers[i1].frame(&b1.ram, slot)?;
                b1.controllers[i1].complete_tx(slot, &frame);
                if let Some(filter) = rx0 {
                    b0.controllers[i0].receive(&mut b0.ram, &frame, filter, None);
                }
                frame
            }
            _ => {
                let frame = external_peer.ok_or(State)?;
                if let Some(filter) = rx0 {
                    b0.controllers[i0].receive(&mut b0.ram, &frame, filter, None);
                }
                if let Some(filter) = rx1 {
                    b1.controllers[i1].receive(&mut b1.ram, &frame, filter, None);
                }
                frame
            }
        };
        Ok(Some((sender_node, frame)))
    }

    /// Resolve one arbitration opportunity across three controllers without a slice of references.
    pub fn arbitrate_three<const RAM_BYTES: usize>(
        node0: (&mut FdcanCluster<RAM_BYTES>, u8),
        node1: (&mut FdcanCluster<RAM_BYTES>, u8),
        node2: (&mut FdcanCluster<RAM_BYTES>, u8),
        external_peer: Option<WireFrame>,
    ) -> Result<Option<(Option<usize>, WireFrame)>, RegisterError> {
        let (b0, u0) = node0;
        let (b1, u1) = node1;
        let (b2, u2) = node2;
        let peer_present = external_peer.is_some();
        let peer_id = if let Some(peer) = &external_peer {
            peer.validate()?;
            Some(peer.id)
        } else {
            None
        };
        let i0 = bus_index(u0)?;
        let a0 = b0.controllers[i0].active();
        let p0 = if a0 {
            b0.controllers[i0].pending_id(&b0.ram)?
        } else {
            None
        };
        let i1 = bus_index(u1)?;
        let a1 = b1.controllers[i1].active();
        let p1 = if a1 {
            b1.controllers[i1].pending_id(&b1.ram)?
        } else {
            None
        };
        let i2 = bus_index(u2)?;
        let a2 = b2.controllers[i2].active();
        let p2 = if a2 {
            b2.controllers[i2].pending_id(&b2.ram)?
        } else {
            None
        };

        let id0 = p0.map(|(_, id)| id);
        let id1 = p1.map(|(_, id)| id);
        let id2 = p2.map(|(_, id)| id);
        if (peer_id.is_some() && (peer_id == id0 || peer_id == id1 || peer_id == id2))
            || (id0.is_some() && (id0 == id1 || id0 == id2))
            || (id1.is_some() && id1 == id2)
        {
            return Err(State);
        }

        let mut best_id = peer_id;
        let mut sender: Option<(usize, u32)> = None;
        if let Some((slot, id)) = p0
            && best_id.is_none_or(|other| id < other)
        {
            best_id = Some(id);
            sender = Some((0, slot));
        }
        if let Some((slot, id)) = p1
            && best_id.is_none_or(|other| id < other)
        {
            best_id = Some(id);
            sender = Some((1, slot));
        }
        if let Some((slot, id)) = p2
            && best_id.is_none_or(|other| id < other)
        {
            best_id = Some(id);
            sender = Some((2, slot));
        }

        let Some(win_id) = best_id else {
            return Ok(None);
        };
        let listeners = usize::from(a0) + usize::from(a1) + usize::from(a2);
        if let Some((node, _)) = sender
            && !peer_present
            && listeners == 1
        {
            match node {
                0 => b0.controllers[i0].tx_error(true)?,
                1 => b1.controllers[i1].tx_error(true)?,
                _ => b2.controllers[i2].tx_error(true)?,
            }
            return Ok(None);
        }

        let sender_node = sender.map(|(node, _)| node);
        let rx0 = if a0 && sender_node != Some(0) {
            Some(b0.controllers[i0].prepare_rx(&b0.ram, win_id, false)?)
        } else {
            None
        };
        let rx1 = if a1 && sender_node != Some(1) {
            Some(b1.controllers[i1].prepare_rx(&b1.ram, win_id, false)?)
        } else {
            None
        };
        let rx2 = if a2 && sender_node != Some(2) {
            Some(b2.controllers[i2].prepare_rx(&b2.ram, win_id, false)?)
        } else {
            None
        };

        let frame = match sender {
            Some((0, slot)) => {
                let frame = b0.controllers[i0].frame(&b0.ram, slot)?;
                b0.controllers[i0].complete_tx(slot, &frame);
                if let Some(filter) = rx1 {
                    b1.controllers[i1].receive(&mut b1.ram, &frame, filter, None);
                }
                if let Some(filter) = rx2 {
                    b2.controllers[i2].receive(&mut b2.ram, &frame, filter, None);
                }
                frame
            }
            Some((1, slot)) => {
                let frame = b1.controllers[i1].frame(&b1.ram, slot)?;
                b1.controllers[i1].complete_tx(slot, &frame);
                if let Some(filter) = rx0 {
                    b0.controllers[i0].receive(&mut b0.ram, &frame, filter, None);
                }
                if let Some(filter) = rx2 {
                    b2.controllers[i2].receive(&mut b2.ram, &frame, filter, None);
                }
                frame
            }
            Some((2, slot)) => {
                let frame = b2.controllers[i2].frame(&b2.ram, slot)?;
                b2.controllers[i2].complete_tx(slot, &frame);
                if let Some(filter) = rx0 {
                    b0.controllers[i0].receive(&mut b0.ram, &frame, filter, None);
                }
                if let Some(filter) = rx1 {
                    b1.controllers[i1].receive(&mut b1.ram, &frame, filter, None);
                }
                frame
            }
            _ => {
                let frame = external_peer.ok_or(State)?;
                if let Some(filter) = rx0 {
                    b0.controllers[i0].receive(&mut b0.ram, &frame, filter, None);
                }
                if let Some(filter) = rx1 {
                    b1.controllers[i1].receive(&mut b1.ram, &frame, filter, None);
                }
                if let Some(filter) = rx2 {
                    b2.controllers[i2].receive(&mut b2.ram, &frame, filter, None);
                }
                frame
            }
        };
        Ok(Some((sender_node, frame)))
    }

    fn arbitrate_heap<const RAM_BYTES: usize>(
        nodes: &mut [(&mut FdcanCluster<RAM_BYTES>, u8)],
        external_peer: Option<WireFrame>,
    ) -> Result<Option<(Option<usize>, WireFrame)>, RegisterError> {
        let peer_present = external_peer.is_some();
        let mut ids: Vec<CanId> = Vec::with_capacity(nodes.len() + usize::from(peer_present));
        if let Some(peer) = &external_peer {
            peer.validate()?;
            ids.push(peer.id);
        }
        let mut winner = external_peer.map(|frame| (None, frame));
        let mut listeners = Vec::with_capacity(nodes.len());
        for (node, (bank, bus)) in nodes.iter().enumerate() {
            let index = bus_index(*bus)?;
            let controller = &bank.controllers[index];
            if !controller.active() {
                continue;
            }
            listeners.push((node, index));
            if let Some((slot, frame)) = controller.pending(&bank.ram)? {
                if ids.contains(&frame.id) {
                    return Err(State);
                }
                ids.push(frame.id);
                if winner.as_ref().is_none_or(|(_, other)| frame.id < other.id) {
                    winner = Some((Some((node, index, slot)), frame));
                }
            }
        }

        let Some((sender, frame)) = winner else {
            return Ok(None);
        };
        if let Some((node, index, _)) = sender
            && !peer_present
            && listeners.len() == 1
        {
            nodes[node].0.controllers[index].tx_error(true)?;
            return Ok(None);
        }

        let sender_node = sender.map(|(node, _, _)| node);
        let mut receptions = Vec::new();
        for (node, index) in listeners {
            if Some(node) != sender_node {
                let bank = &nodes[node].0;
                let filter = bank.controllers[index].prepare_rx(&bank.ram, frame.id, false)?;
                receptions.push((node, index, filter));
            }
        }
        if let Some((node, index, slot)) = sender {
            nodes[node].0.controllers[index].complete_tx(slot, &frame);
        }
        for (node, index, filter) in receptions {
            let bank = &mut nodes[node].0;
            bank.controllers[index].receive(&mut bank.ram, &frame, filter, None);
        }
        Ok(Some((sender_node, frame)))
    }
}
