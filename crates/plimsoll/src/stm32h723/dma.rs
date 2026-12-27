//! STM32H723 DMA1 and DMAMUX1 channels 0–7, RM0468 Rev 3 Table 7,
//! §§15.3–5, 17.3.2, 17.4.4, 17.6.1 and 53.5.19.

use super::RegisterError;

const LISR: u32 = 0x4002_0000;
const LIFCR: u32 = 0x4002_0008;
const CR: u32 = 0x4002_0010;
const NDTR: u32 = 0x4002_0014;
const PAR: u32 = 0x4002_0018;
const M0AR: u32 = 0x4002_001c;
const FCR: u32 = 0x4002_0024;
const MUX: u32 = 0x4002_0800;
const USART3_RDR: u32 = 0x4000_4824;
const USART3_RX: u32 = 45;
const USART3_TX: u32 = 46;
const USART3_TDR: u32 = 0x4000_4828;
const UART5_RDR: u32 = 0x4000_5024;
const UART5_RX: u32 = 65;
const M2P: u32 = 1 << 6;
const EGE: u32 = 1 << 9;

const EN: u32 = 1;
const TEIE: u32 = 1 << 2;
const HTIE: u32 = 1 << 3;
const TCIE: u32 = 1 << 4;
const CIRC: u32 = 1 << 8;
const MINC: u32 = 1 << 10;
const PL: u32 = 3 << 16;
const TRBUFF: u32 = 1 << 20;

const TEIF: u32 = 1 << 3;
const HTIF: u32 = 1 << 4;
const TCIF: u32 = 1 << 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stream {
    mux: u32,
    control: u32,
    peripheral: u32,
    memory: u32,
    count: u16,
    remaining: u16,
    flags: u32,
    fifo: u32,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            mux: 0,
            control: 0,
            peripheral: 0,
            memory: 0,
            count: 0,
            remaining: 0,
            flags: 0,
            fifo: 0x21,
        }
    }
}

fn mux_lane(address: u32, width: usize) -> Result<usize, RegisterError> {
    let lane = (address & 3) as usize;
    if !matches!(width, 1 | 2 | 4) || !lane.is_multiple_of(width) {
        return Err(RegisterError::Access);
    }
    Ok(lane)
}

impl Stream {
    fn read(&self, address: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        if address & !3 == MUX {
            let lane = mux_lane(address, dst.len())?;
            dst.copy_from_slice(&self.mux.to_le_bytes()[lane..lane + dst.len()]);
            return Ok(());
        }
        if dst.len() != 4 {
            return Err(RegisterError::Access);
        }
        let value = match address {
            CR => self.control,
            NDTR => u32::from(self.remaining),
            PAR => self.peripheral,
            M0AR => self.memory,
            FCR => self.fifo,
            _ => return Err(RegisterError::Access),
        };
        dst.copy_from_slice(&value.to_le_bytes());
        Ok(())
    }

    fn write(&mut self, address: u32, src: &[u8]) -> Result<(), RegisterError> {
        if address & !3 == MUX {
            let lane = mux_lane(address, src.len())?;
            let mut bytes = self.mux.to_le_bytes();
            bytes[lane..lane + src.len()].copy_from_slice(src);
            let value = u32::from_le_bytes(bytes);
            if !matches!(value & !EGE, 0 | USART3_RX | USART3_TX | UART5_RX) {
                return Err(RegisterError::Configuration);
            }
            self.mux = value;
            return Ok(());
        }
        let value = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
        match address {
            CR => self.configure(value)?,
            NDTR | PAR | M0AR if self.control & EN != 0 => {}
            NDTR => {
                self.count = u16::try_from(value).map_err(|_| RegisterError::Configuration)?;
                self.remaining = self.count;
            }
            PAR => self.peripheral = value,
            M0AR => self.memory = value,
            FCR => {
                // The FIFO is empty between direct transfers. FS is read-only.
                if value & !0xbb != 0 {
                    return Err(RegisterError::Configuration);
                }
                let threshold = if self.control & EN != 0 {
                    self.fifo & 3
                } else {
                    value & 3
                };
                self.fifo = 0x20 | (value & 0x80) | threshold;
            }
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    fn configure(&mut self, mut value: u32) -> Result<(), RegisterError> {
        // Direct mode, single beats, fixed peripheral, DMA flow control.
        const CONFIG: u32 = M2P | CIRC | MINC | PL | TRBUFF;
        const INTERRUPTS: u32 = (1 << 1) | TEIE | HTIE | TCIE;
        if value & !(CONFIG | INTERRUPTS | EN) != 0 {
            return Err(RegisterError::Configuration);
        }
        if self.control & EN != 0 {
            // PL, DIR and MINC are write-protected while EN is high (§15.5.5),
            // including a whole-register write requesting a stop.
            const PROTECTED: u32 = PL | M2P | MINC;
            value = (value & !PROTECTED) | (self.control & PROTECTED);
            if (self.control ^ value) & CIRC != 0 || (value & EN != 0 && value & TRBUFF == 0) {
                return Err(RegisterError::State);
            }
            if value & EN == 0 {
                // No outstanding beats to drain at this boundary (§15.3.16).
                self.flags |= TCIF;
            }
        } else if value & EN != 0 {
            if self.flags != 0 {
                return Err(RegisterError::State);
            }
            // ES0491 Rev 9 §2.5.1 requires TRBUFF to avoid the USART lockup.
            let endpoint = matches!(
                (self.peripheral, value & M2P),
                (USART3_RDR | UART5_RDR, 0) | (USART3_TDR, M2P)
            );
            if value & TRBUFF == 0 || !endpoint || !self.count.is_multiple_of(2) {
                return Err(RegisterError::Configuration);
            }
            let last = u32::from(self.count.saturating_sub(1));
            if value & MINC != 0 && self.memory.checked_add(last).is_none() {
                return Err(RegisterError::Configuration);
            }
            self.remaining = self.count;
        }
        self.control = value;
        Ok(())
    }

    fn irq_asserted(&self) -> bool {
        (self.flags & HTIF != 0 && self.control & HTIE != 0)
            || (self.flags & TCIF != 0 && self.control & TCIE != 0)
            || (self.flags & TEIF != 0 && self.control & TEIE != 0)
    }

    fn route(&self) -> u32 {
        if self.control & EN == 0 {
            0
        } else {
            self.mux & !EGE
        }
    }

    fn address(&self) -> u32 {
        // The increment range was checked when EN rose. M0AR is the programmed base.
        if self.control & MINC == 0 {
            self.memory
        } else {
            self.memory + u32::from(self.count - self.remaining)
        }
    }

    fn finish(&mut self, success: bool) {
        if !success {
            self.flags |= TEIF;
            self.control &= !EN;
            return;
        }
        self.remaining -= 1;
        if self.remaining == self.count / 2 {
            self.flags |= HTIF;
        }
        if self.remaining == 0 {
            self.flags |= TCIF;
            if self.control & CIRC != 0 {
                self.remaining = self.count;
            } else {
                self.control &= !EN;
            }
        }
    }
}

const SHIFTS: [u32; 4] = [0, 6, 16, 22];

/// Peripheral effect of a granted request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DmaBeat {
    /// Consume the offered RDR byte, including on a failed memory write.
    Receive,
    /// Queue the fetched byte in TDR.
    Transmit(u8),
    /// A source read failed. Leave the transmitter alone.
    ReadError,
}

/// Requests offered at one bus opportunity, each with the oldest RDR byte or TDR space.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Requests {
    pub usart3_rx: Option<u8>,
    pub usart3_tx: bool,
    pub uart5_rx: Option<u8>,
}

impl Requests {
    fn pending(&self, route: u32) -> bool {
        match route {
            USART3_RX => self.usart3_rx.is_some(),
            USART3_TX => self.usart3_tx,
            UART5_RX => self.uart5_rx.is_some(),
            _ => false,
        }
    }
}

/// The request that won arbitration and what its peripheral must do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Winner {
    Usart3(DmaBeat),
    Uart5Receive,
}

/// Eight DMA1 streams with byte transfers to and from USART3 and from UART5.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Dma1 {
    streams: [Stream; 8],
}

fn decode(address: u32) -> Result<(usize, u32), RegisterError> {
    if (MUX..MUX + 32).contains(&address) {
        Ok((((address - MUX) / 4) as usize, MUX + (address & 3)))
    } else if (CR..CR + 8 * 24).contains(&address) {
        Ok((((address - CR) / 24) as usize, CR + (address - CR) % 24))
    } else {
        Err(RegisterError::Access)
    }
}

impl Dma1 {
    /// Read an aligned DMA word or an aligned DMAMUX byte, halfword or word.
    ///
    /// # Errors
    /// Returns an access diagnostic for unsupported reads.
    pub fn read(&self, address: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        if address == LISR || address == LISR + 4 {
            if dst.len() != 4 {
                return Err(RegisterError::Access);
            }
            let base = (address - LISR) as usize;
            let mut flags = 0;
            for (i, shift) in SHIFTS.iter().enumerate() {
                flags |= self.streams[base + i].flags << shift;
            }
            dst.copy_from_slice(&flags.to_le_bytes());
            return Ok(());
        }
        let (i, reg) = decode(address)?;
        self.streams[i].read(reg, dst)
    }

    /// Configure direct mode with even counts. Clear flags before enabling.
    ///
    /// # Errors
    /// Rejects unsupported accesses, settings and conflicting active routes before mutation.
    pub fn write(&mut self, address: u32, src: &[u8]) -> Result<(), RegisterError> {
        if address == LIFCR || address == LIFCR + 4 {
            let clear = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
            if clear & !0x0f7d_0f7d != 0 {
                return Err(RegisterError::Configuration);
            }
            let base = (address - LIFCR) as usize;
            for (i, shift) in SHIFTS.iter().enumerate() {
                self.streams[base + i].flags &= !(clear >> shift);
            }
            return Ok(());
        }
        let (i, reg) = decode(address)?;
        let mut next = self.streams[i];
        next.write(reg, src)?;
        let route = next.route();
        if route != 0 {
            let source = match route {
                USART3_RX => USART3_RDR,
                USART3_TX => USART3_TDR,
                _ => UART5_RDR,
            };
            if next.peripheral != source {
                return Err(RegisterError::Configuration);
            }
            // RM0468 §17.4.4 forbids sharing a nonzero request while both streams run.
            if self
                .streams
                .iter()
                .enumerate()
                .any(|(j, s)| i != j && s.route() == route)
            {
                return Err(RegisterError::State);
            }
        }
        self.streams[i] = next;
        Ok(())
    }

    /// Level of stream 0's interrupt output (external IRQ 11).
    pub fn irq_asserted(&self) -> bool {
        self.streams[0].irq_asserted()
    }

    pub(super) fn level(&self, index: usize) -> bool {
        self.streams[index].irq_asserted()
    }

    // RM0468 §15.3.6. Replace only on strictly higher priority.
    fn select(&mut self, requests: &Requests) -> Option<&mut Stream> {
        let mut best = None;
        let mut priority = 0;
        for (i, s) in self.streams.iter().enumerate() {
            if requests.pending(s.route())
                && s.remaining != 0
                && (best.is_none() || s.control & PL > priority)
            {
                best = Some(i);
                priority = s.control & PL;
            }
        }
        Some(&mut self.streams[best?])
    }

    /// Inject one receive request. A failed write still consumes the byte.
    pub fn usart3_rx(&mut self, byte: u8, write: impl FnOnce(u32, u8) -> bool) -> bool {
        self.grant(Some(byte), false, |_| unreachable!(), write)
            .is_some()
    }

    /// Supply the oldest RDR byte if requested and whether TDR requests data.
    /// Apply the returned peripheral effect before the next grant. A failed memory
    /// access (None on read or false on write) stops the stream. No grant returns None.
    pub fn grant(
        &mut self,
        rx: Option<u8>,
        tx: bool,
        read: impl FnOnce(u32) -> Option<u8>,
        write: impl FnOnce(u32, u8) -> bool,
    ) -> Option<DmaBeat> {
        let requests = Requests {
            usart3_rx: rx,
            usart3_tx: tx,
            uart5_rx: None,
        };
        match self.arbitrate(requests, read, write)? {
            Winner::Usart3(beat) => Some(beat),
            Winner::Uart5Receive => None,
        }
    }

    pub(super) fn arbitrate(
        &mut self,
        requests: Requests,
        read: impl FnOnce(u32) -> Option<u8>,
        write: impl FnOnce(u32, u8) -> bool,
    ) -> Option<Winner> {
        let s = self.select(&requests)?;
        if s.route() == USART3_TX {
            let byte = read(s.address());
            s.finish(byte.is_some());
            let beat = byte.map_or(DmaBeat::ReadError, DmaBeat::Transmit);
            return Some(Winner::Usart3(beat));
        }
        let (byte, winner) = if s.route() == UART5_RX {
            (requests.uart5_rx?, Winner::Uart5Receive)
        } else {
            (requests.usart3_rx?, Winner::Usart3(DmaBeat::Receive))
        };
        s.finish(write(s.address(), byte));
        Some(winner)
    }
}
