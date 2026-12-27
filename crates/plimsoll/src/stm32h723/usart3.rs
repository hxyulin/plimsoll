//! FIFO mode. RM0468 Rev 3 Table 418 and §§53.5.4–6, 53.5.19 and 53.8.

use super::{RegisterError, usart::frame_high};

const CR1: u32 = 0x00;
const CR2: u32 = 0x04;
const CR3: u32 = 0x08;
const BRR: u32 = 0x0c;
const ISR: u32 = 0x1c;
const ICR: u32 = 0x20;
const RDR: u32 = 0x24;
const TDR: u32 = 0x28;
const PRESC: u32 = 0x2c;

const UE: u32 = 1;
const RE: u32 = 1 << 2;
const TE: u32 = 1 << 3;
const IDLEIE: u32 = 1 << 4;
const RXFNEIE: u32 = 1 << 5;
const TCIE: u32 = 1 << 6;
const TXFNFIE: u32 = 1 << 7;
const PEIE: u32 = 1 << 8;
const PCE: u32 = 1 << 10;
const M0: u32 = 1 << 12;
const EVEN_8: u32 = M0 | PCE;
const STOP2: u32 = 2 << 12;
const PE: u32 = 1;
const FIFOEN: u32 = 1 << 29;
const TXFEIE: u32 = 1 << 30;
const EIE: u32 = 1;
const DMAT: u32 = 1 << 7;
const DMAR: u32 = 1 << 6;
const TXFTIE: u32 = 1 << 23;
const FE: u32 = 2;
const NE: u32 = 4;
const ORE: u32 = 8;
const IDLE: u32 = 1 << 4;
const RXFNE: u32 = 1 << 5;
const TC: u32 = 1 << 6;
const TXFNF: u32 = 1 << 7;
const TEACK: u32 = 1 << 21;
const REACK: u32 = 1 << 22;
const TXFE: u32 = 1 << 23;
const RXFF: u32 = 1 << 24;
const RXFT: u32 = 1 << 26;
const TXFT: u32 = 1 << 27;

// Sixteen FIFO locations plus RDR on receive or the shift register on transmit.
const CAPACITY: usize = 17;
const BIT_SAMPLES: u32 = 16;
const FRAME_SAMPLES: u32 = 10 * BIT_SAMPLES;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Queue {
    data: [u8; CAPACITY],
    head: usize,
    len: usize,
}

impl Queue {
    fn push(&mut self, byte: u8) {
        self.data[(self.head + self.len) % CAPACITY] = byte;
        self.len += 1;
    }

    fn front(&self) -> u8 {
        self.data[self.head]
    }

    fn pop(&mut self) -> u8 {
        let byte = self.front();
        self.head = (self.head + 1) % CAPACITY;
        self.len -= 1;
        byte
    }
}

/// Completed line observations after receiver startup. The caller supplies frame timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RxEvent {
    /// One good payload byte in the configured format.
    Byte(u8),
    /// Twelve sampled bits, start at bit 0, parity at 9 and stops at 10 and 11.
    Frame8E2(u16),
    /// A full idle frame following data.
    Idle,
    /// Bad stop bit in DMA reception with DDRE clear.
    FramingError,
    /// Noise detected by majority sampling in DMA reception with DDRE clear.
    Noise,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Serial<const BASE: u32> {
    cr2: u32,
    cr1: u32,
    cr3: u32,
    divisor: u32,
    flags: u32,
    tc_cleared: bool,
    txfe_cleared: bool,
    idle_armed: bool,
    rx: Queue,
    tx: Queue,
    remaining_samples: u32,
}

impl<const BASE: u32> Serial<BASE> {
    fn rx_enabled(&self) -> bool {
        self.cr1 & (UE | RE) == UE | RE
    }

    fn tx_enabled(&self) -> bool {
        self.cr1 & (UE | TE) == UE | TE
    }

    fn status(&self) -> u32 {
        let mut value = self.flags;
        if self.tx.len < CAPACITY {
            value |= TXFNF;
        }
        if self.tx_enabled() {
            value |= TEACK;
        }
        if !self.tc_cleared {
            value |= TC;
        }
        if self.cr1 & FIFOEN != 0 {
            if self.tx.len <= 1 && !self.txfe_cleared {
                value |= TXFE;
            }
            // TXFTCFG = 0 means at least two empty FIFO slots.
            if self.cr1 & UE != 0 && self.tx.len <= CAPACITY - 2 {
                value |= TXFT;
            }
        }
        if self.rx_enabled() {
            value |= REACK;
        }
        if self.rx.len != 0 {
            value |= RXFNE;
        }
        if self.rx.len >= 2 {
            value |= RXFT;
        }
        if self.rx.len == CAPACITY {
            value |= RXFF;
        }
        value
    }

    pub(super) fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        let addr = addr - BASE;
        if dst.len() != 4 && !(addr == RDR && matches!(dst.len(), 1 | 2)) {
            return Err(RegisterError::Access);
        }
        let word = match addr {
            CR1 => self.cr1,
            CR2 => self.cr2,
            PRESC => 0,
            CR3 => self.cr3,
            BRR => self.divisor,
            ISR => self.status(),
            RDR if self.rx.len == 0 => 0, // Unspecified empty read data, never a valid character.
            RDR => u32::from(self.rx.pop()),
            _ => return Err(RegisterError::Access),
        };
        dst.copy_from_slice(&word.to_le_bytes()[..dst.len()]);
        Ok(())
    }

    pub(super) fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), RegisterError> {
        let addr = addr - BASE;
        if addr == TDR {
            return self.transmit(src);
        }
        let value = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
        match addr {
            CR1 => {
                let interrupts = PEIE | IDLEIE | RXFNEIE | TCIE | TXFNFIE | TXFEIE;
                if (BASE == 0x4000_5000 && value & TE != 0)
                    || value & !(M0 | PCE | FIFOEN | RE | TE | UE | interrupts) != 0
                    || (value & UE != 0
                        && !matches!(
                            (value & (M0 | PCE), self.cr2, value & TE),
                            (0, 0, _) | (EVEN_8, STOP2, 0)
                        ))
                    || (value & UE != 0
                        && (value & FIFOEN == 0 || value & (RE | TE) == 0 || self.divisor < 16))
                {
                    return Err(RegisterError::Configuration);
                }
                if self.cr1 & UE != 0
                    && ((self.cr1 ^ value) & (FIFOEN | M0 | PCE) != 0
                        || (value & UE != 0 && (self.cr1 ^ value) & (RE | TE) != 0))
                {
                    return Err(RegisterError::State);
                }
                if value & UE == 0 {
                    *self = Self {
                        cr2: self.cr2,
                        cr3: self.cr3,
                        divisor: self.divisor,
                        ..Self::default()
                    };
                }
                self.cr1 = value;
            }
            CR2 | BRR | PRESC if self.cr1 & UE != 0 => return Err(RegisterError::State),
            CR2 if matches!(value, 0 | STOP2) => self.cr2 = value,
            PRESC if value == 0 => {}
            BRR if value <= 0xffff => self.divisor = value,
            CR3 if value & !(DMAT | DMAR | EIE | TXFTIE) == 0 => self.cr3 = value,
            // ICR bit 5 clears TXFE, independently of ISR bit 5 (RXFNE).
            ICR if value & !0xff == 0 => {
                self.flags &= !value;
                self.tc_cleared |= value & TC != 0;
                self.txfe_cleared |= value & (1 << 5) != 0;
            }
            CR2 | CR3 | BRR | PRESC | ICR => return Err(RegisterError::Configuration),
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    fn transmit(&mut self, src: &[u8]) -> Result<(), RegisterError> {
        let byte = match src {
            [byte] | [byte, 0] | [byte, 0, 0, 0] => *byte,
            [_, _] | [_, _, _, _] => return Err(RegisterError::Configuration),
            _ => return Err(RegisterError::Access),
        };
        if !self.tx_enabled() || self.tx.len == CAPACITY {
            return Err(RegisterError::State);
        }
        if self.tx.len == 0 {
            self.remaining_samples = FRAME_SAMPLES;
        }
        self.tx.push(byte);
        self.tc_cleared = true;
        self.txfe_cleared = false;
        Ok(())
    }

    pub(super) fn tx_high(&self) -> Option<bool> {
        self.tx_enabled().then(|| {
            self.tx.len == 0 || frame_high(self.tx.front(), self.remaining_samples, BIT_SAMPLES)
        })
    }

    pub(super) fn advance_tx(&mut self, mut samples: u32) {
        while self.tx.len != 0 {
            if samples < self.remaining_samples {
                self.remaining_samples -= samples;
                return;
            }
            samples -= self.remaining_samples;
            self.tx.pop();
            if self.tx.len == 0 {
                self.remaining_samples = 0;
                // §53.5.5 requires TXFE at the end of the stop bit.
                self.tc_cleared = self.txfe_cleared;
            } else {
                self.remaining_samples = FRAME_SAMPLES;
                self.txfe_cleared = false;
            }
        }
    }

    pub(super) fn input(&mut self, event: RxEvent) -> Result<(), RegisterError> {
        if !self.rx_enabled() {
            return Err(RegisterError::State);
        }
        match event {
            RxEvent::Byte(byte) => self.receive(byte),
            RxEvent::Frame8E2(bits) => {
                if self.cr2 != STOP2 || bits & !0xffe != 0 {
                    return Err(RegisterError::Configuration);
                }
                // RM0468 §§53.5.6, 53.5.12. Only the first stop bit participates in FE.
                let parity = (bits & 0x3fe).count_ones() % 2;
                let errors = (parity * PE) | (u32::from(bits & 0x400 == 0) * FE);
                if errors == 0 {
                    self.receive((bits >> 1) as u8);
                } else if self.cr3 & DMAR == 0 {
                    return Err(RegisterError::State);
                } else {
                    self.flags |= errors;
                }
            }
            RxEvent::Idle => {
                if self.idle_armed {
                    self.flags |= IDLE;
                    self.idle_armed = false;
                }
            }
            // §53.8.4 DDRE=0: report the error without requesting DMA for this character.
            RxEvent::FramingError | RxEvent::Noise if self.cr3 & DMAR == 0 => {
                return Err(RegisterError::State);
            }
            RxEvent::FramingError => self.flags |= FE,
            RxEvent::Noise => self.flags |= NE,
        }
        Ok(())
    }

    fn receive(&mut self, byte: u8) {
        if self.rx.len == CAPACITY {
            self.flags |= ORE;
        } else {
            self.rx.push(byte);
            self.idle_armed = true;
        }
    }

    pub(super) fn irq_asserted(&self) -> bool {
        let status = self.status();
        self.cr1 & status & (IDLEIE | RXFNEIE | TCIE | TXFNFIE) != 0
            || (self.cr1 & PEIE != 0 && self.flags & PE != 0)
            || (self.cr1 & RXFNEIE != 0 && self.flags & ORE != 0)
            || (self.cr1 & TXFEIE != 0 && status & TXFE != 0)
            || (self.cr3 & TXFTIE != 0 && status & TXFT != 0)
            || (self.cr3 & EIE != 0 && self.flags & (ORE | NE | FE) != 0)
    }

    pub(super) fn tx_request(&self) -> bool {
        self.tx_enabled() && self.cr3 & DMAT != 0 && self.tx.len < CAPACITY
    }

    pub(super) fn request(&self) -> Option<u8> {
        (self.cr3 & DMAR != 0 && self.rx.len > 0).then_some(self.rx.front())
    }

    pub(super) fn pop(&mut self) {
        self.rx.pop();
    }
}
