//! FIFO reception. RM0468 Rev 3 Table 418 and §§53.5.4, 53.5.6, 53.5.19 and 53.8.

use super::RegisterError;

const CR1: u32 = 0x4000_4800;
const CR2: u32 = 0x4000_4804;
const CR3: u32 = 0x4000_4808;
const BRR: u32 = 0x4000_480c;
const ISR: u32 = 0x4000_481c;
const ICR: u32 = 0x4000_4820;
const RDR: u32 = 0x4000_4824;
const PRESC: u32 = 0x4000_482c;

const UE: u32 = 1;
const RE: u32 = 1 << 2;
const IDLEIE: u32 = 1 << 4;
const RXFNEIE: u32 = 1 << 5;
const FIFOEN: u32 = 1 << 29;
const EIE: u32 = 1;
const DMAR: u32 = 1 << 6;
const FE: u32 = 2;
const NE: u32 = 4;
const ORE: u32 = 8;
const IDLE: u32 = 1 << 4;
const RXFNE: u32 = 1 << 5;
const TC: u32 = 1 << 6;
const TXFNF: u32 = 1 << 7;
const REACK: u32 = 1 << 22;
const TXFE: u32 = 1 << 23;
const RXFF: u32 = 1 << 24;
const RXFT: u32 = 1 << 26;
const TXFT: u32 = 1 << 27;

// §53.8.9: sixteen FIFO locations plus RDR. The eighteenth byte overruns.
const CAPACITY: usize = 17;

/// Completed line observations after receiver startup. The caller supplies frame timing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RxEvent {
    /// One correctly sampled 8N1 character.
    Byte(u8),
    /// A full idle frame following data.
    Idle,
    /// Bad stop bit in DMA reception with DDRE clear.
    FramingError,
    /// Noise detected by majority sampling in DMA reception with DDRE clear.
    Noise,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Usart3Rx {
    cr1: u32,
    cr3: u32,
    divisor: u32,
    flags: u32,
    tc_cleared: bool,
    txfe_cleared: bool,
    idle_armed: bool,
    data: [u8; CAPACITY],
    head: usize,
    len: usize,
}

impl Usart3Rx {
    fn enabled(&self) -> bool {
        self.cr1 & (UE | RE) == UE | RE
    }

    fn status(&self) -> u32 {
        let mut value = TXFNF | self.flags;
        if !self.tc_cleared {
            value |= TC;
        }
        if self.cr1 & FIFOEN != 0 {
            if !self.txfe_cleared {
                value |= TXFE;
            }
            if self.cr1 & UE != 0 {
                value |= TXFT;
            }
        }
        if self.enabled() {
            value |= REACK;
        }
        if self.len != 0 {
            value |= RXFNE;
        }
        if self.len >= 2 {
            value |= RXFT;
        }
        if self.len == CAPACITY {
            value |= RXFF;
        }
        value
    }

    pub(super) fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        if dst.len() != 4 && !(addr == RDR && matches!(dst.len(), 1 | 2)) {
            return Err(RegisterError::Access);
        }
        let word = match addr {
            CR1 => self.cr1,
            CR2 | PRESC => 0,
            CR3 => self.cr3,
            BRR => self.divisor,
            ISR => self.status(),
            RDR if self.len == 0 => 0, // Unspecified empty read data, never a valid character.
            RDR => u32::from(self.pop()),
            _ => return Err(RegisterError::Access),
        };
        dst.copy_from_slice(&word.to_le_bytes()[..dst.len()]);
        Ok(())
    }

    pub(super) fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), RegisterError> {
        let value = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
        match addr {
            CR1 => {
                if value & !(FIFOEN | RE | UE | IDLEIE | RXFNEIE) != 0
                    || (value & UE != 0
                        && (value & (FIFOEN | RE) != FIFOEN | RE || self.divisor < 16))
                {
                    return Err(RegisterError::Configuration);
                }
                if self.cr1 & UE != 0 && (self.cr1 ^ value) & FIFOEN != 0 {
                    return Err(RegisterError::State);
                }
                if value & UE == 0 {
                    self.flags = 0;
                    self.tc_cleared = false;
                    self.txfe_cleared = false;
                    self.idle_armed = false;
                    self.len = 0;
                    self.head = 0;
                }
                self.cr1 = value;
            }
            CR2 | BRR | PRESC if self.cr1 & UE != 0 => return Err(RegisterError::State),
            CR2 | PRESC if value == 0 => {}
            BRR if value <= 0xffff => self.divisor = value,
            CR3 if value & !(DMAR | EIE) == 0 => self.cr3 = value,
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

    pub(super) fn input(&mut self, event: RxEvent) -> Result<(), RegisterError> {
        if !self.enabled() {
            return Err(RegisterError::State);
        }
        match event {
            RxEvent::Byte(_) if self.len == CAPACITY => self.flags |= ORE,
            RxEvent::Byte(byte) => {
                self.data[(self.head + self.len) % CAPACITY] = byte;
                self.len += 1;
                self.idle_armed = true;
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

    pub(super) fn irq_asserted(&self) -> bool {
        (self.cr1 & IDLEIE != 0 && self.flags & IDLE != 0)
            || (self.cr1 & RXFNEIE != 0 && (self.len != 0 || self.flags & ORE != 0))
            || (self.cr3 & EIE != 0 && self.flags & (ORE | NE | FE) != 0)
    }

    pub(super) fn request(&self) -> Option<u8> {
        (self.cr3 & DMAR != 0 && self.len > 0).then_some(self.data[self.head])
    }

    pub(super) fn pop(&mut self) -> u8 {
        let byte = self.data[self.head];
        self.head = (self.head + 1) % CAPACITY;
        self.len -= 1;
        byte
    }
}
