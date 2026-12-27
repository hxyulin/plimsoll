//! STM32H723 DMA1 stream 0 and DMAMUX1 channel 0, RM0468 Rev 3 Table 7,
//! §§15.3–5, 17.3.2, 17.4.4, 17.6.1 and 53.8.12.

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
const UART5_RDR: u32 = 0x4000_5024;
const UART5_RX: u32 = 65;
const USART3_RX: u32 = 45;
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

/// One DMA1 receive stream in direct mode, with one serial request per byte.
///
/// DMA1, DMAMUX1, the serial port and the destination memory must already be clocked.
/// Each request completes or fails before the next bus transaction. Only the caller
/// owns the RAM and decides whether a DMA bus write succeeds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dma1Stream0 {
    mux: u32,
    control: u32,
    peripheral: u32,
    memory: u32,
    count: u16,
    remaining: u16,
    flags: u32,
    fifo: u32,
}

impl Default for Dma1Stream0 {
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

impl Dma1Stream0 {
    /// Read one register by absolute address. The DMA registers require aligned words.
    /// DMAMUX1 also accepts aligned halfwords and bytes.
    ///
    /// # Errors
    ///
    /// Returns [`RegisterError::Access`] for unsupported registers, directions or
    /// widths without touching the destination.
    pub fn read(&self, address: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        if address & !3 == MUX {
            let lane = mux_lane(address, dst.len())?;
            dst.copy_from_slice(&self.mux.to_le_bytes()[lane..lane + dst.len()]);
            return Ok(());
        }
        if dst.len() != 4 {
            return Err(RegisterError::Access);
        }
        let value = match address {
            LISR => self.flags,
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

    /// Write one register. Only byte-wide peripheral-to-memory transfers from USART3 or UART5
    /// are supported. Use an even transfer count to make the halfway point exact.
    ///
    /// # Errors
    ///
    /// Unsupported accesses, configurations and forbidden state changes return
    /// [`RegisterError`] without mutation. Clear all stream flags before re-enabling.
    pub fn write(&mut self, address: u32, src: &[u8]) -> Result<(), RegisterError> {
        if address & !3 == MUX {
            let lane = mux_lane(address, src.len())?;
            let mut bytes = self.mux.to_le_bytes();
            bytes[lane..lane + src.len()].copy_from_slice(src);
            let value = u32::from_le_bytes(bytes);
            if !matches!(value & !EGE, 0 | USART3_RX | UART5_RX) {
                return Err(RegisterError::Configuration);
            }
            self.mux = value;
            return Ok(());
        }
        let value = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
        match address {
            LIFCR => {
                // RM0468 §15.5.3 accepts the stream-wide clear including FEIF and DMEIF.
                if value & !0x3d != 0 {
                    return Err(RegisterError::Configuration);
                }
                self.flags &= !value;
            }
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
        const CONFIG: u32 = CIRC | MINC | PL | TRBUFF;
        const INTERRUPTS: u32 = (1 << 1) | TEIE | HTIE | TCIE;
        if value & !(CONFIG | INTERRUPTS | EN) != 0 {
            return Err(RegisterError::Configuration);
        }
        if self.control & EN != 0 {
            // PL and MINC are write-protected while EN is high (§15.5.5),
            // including a whole-register write requesting a stop.
            const PROTECTED: u32 = PL | MINC;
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
            if value & TRBUFF == 0
                || !matches!(self.peripheral, USART3_RDR | UART5_RDR)
                || !self.count.is_multiple_of(2)
            {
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

    /// Level of DMA1 stream 0's interrupt output (external IRQ 11).
    pub fn irq_asserted(&self) -> bool {
        (self.flags & HTIF != 0 && self.control & HTIE != 0)
            || (self.flags & TCIF != 0 && self.control & TCIE != 0)
            || (self.flags & TEIF != 0 && self.control & TEIE != 0)
    }

    /// Offer one USART3 RX request and its RDR byte. A false return leaves the request
    /// unacknowledged. A true return acknowledges it, even on a destination bus error.
    ///
    /// The callback performs one write at the absolute byte address and returns true
    /// on success. Return false for a bus error without modifying memory.
    pub fn usart3_rx(&mut self, byte: u8, write: impl FnOnce(u32, u8) -> bool) -> bool {
        self.peripheral == USART3_RDR && self.receive(USART3_RX, byte, write)
    }

    pub(super) fn uart5_rx(&mut self, byte: u8, write: impl FnOnce(u32, u8) -> bool) -> bool {
        self.peripheral == UART5_RDR && self.receive(UART5_RX, byte, write)
    }

    fn receive(&mut self, request: u32, byte: u8, write: impl FnOnce(u32, u8) -> bool) -> bool {
        if self.control & EN == 0 || self.mux & !EGE != request || self.remaining == 0 {
            return false;
        }
        // The increment range was checked when EN rose. M0AR is the programmed base.
        let address = if self.control & MINC == 0 {
            self.memory
        } else {
            self.memory + u32::from(self.count - self.remaining)
        };
        if !write(address, byte) {
            self.flags |= TEIF;
            self.control &= !EN;
            return true;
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
        true
    }
}
