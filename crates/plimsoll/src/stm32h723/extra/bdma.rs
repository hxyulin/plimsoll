//! RM0468 Rev 3 Tables 6, 7, 115 and 121, §§16.4.5–7, 16.6.1–6, 17.3.3 and 17.6.2.
//! Requests and register accesses are serialized (ES0491 Rev 9 §§2.4.1 and 2.6).

use super::RegisterError;
use core::ops::Range;

const ISR: u32 = 0x5802_5400;
const IFCR: u32 = ISR + 4;
const CCR0: u32 = ISR + 8;
const MUX: u32 = 0x5802_5800;
const SRAM4: u32 = 0x3800_0000;
const EN: u32 = 1;
const DIR: u32 = 1 << 4;
const CIRC: u32 = 1 << 5;
const PINC: u32 = 1 << 6;
const MINC: u32 = 1 << 7;
const MEM2MEM: u32 = 1 << 14;
const TCIF: u32 = 2;
const HTIF: u32 = 4;
const TEIF: u32 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Channel {
    ccr: u32,
    count: u32,
    remaining: u32,
    peripheral: u32,
    memory: u32,
    mux: u32,
    flags: u32,
}

impl Channel {
    fn configure(&mut self, value: u32) -> Result<(), RegisterError> {
        if value & !0x7fff != 0 {
            return Err(RegisterError::Configuration);
        }
        if self.ccr & EN != 0 {
            // §16.6.3 forbids changing CIRC or interrupt enables while active.
            if (self.ccr ^ value) & (CIRC | 0x0e) != 0 {
                return Err(RegisterError::State);
            }
            self.ccr = (self.ccr & !EN) | (value & EN);
            return Ok(());
        }
        if value & (MEM2MEM | CIRC) == MEM2MEM | CIRC
            || value >> 8 & 3 == 3
            || value >> 10 & 3 == 3
            || value & (MEM2MEM | PINC) == PINC
        {
            return Err(RegisterError::Configuration);
        }
        if value & EN != 0 && self.flags & TEIF != 0 {
            return Err(RegisterError::State);
        }
        self.ccr = value;
        Ok(())
    }

    fn peripheral_width(&self) -> u32 {
        1 << (self.ccr >> 8 & 3)
    }

    fn range(&self, memory: bool) -> Option<Range<usize>> {
        let (base, width, increment) = if memory {
            (self.memory, 1 << (self.ccr >> 10 & 3), MINC)
        } else {
            (self.peripheral, self.peripheral_width(), PINC)
        };
        let mut offset = (base & !(width - 1)).checked_sub(SRAM4)?;
        if self.ccr & increment != 0 {
            offset = offset.checked_add((self.count - self.remaining) * width)?;
        }
        let end = offset.checked_add(width)?;
        (end <= 0x4000).then_some(offset as usize..end as usize)
    }

    fn fault(&mut self) {
        self.flags |= TEIF;
        self.ccr &= !EN;
    }

    fn finish(&mut self) {
        self.remaining -= 1;
        if self.remaining == self.count / 2 {
            self.flags |= HTIF;
        }
        if self.remaining == 0 {
            self.flags |= TCIF;
            if self.ccr & CIRC != 0 {
                self.remaining = self.count;
            }
        }
    }
}

/// Eight-channel basic DMA with DMAMUX2 direct requests. Register addresses are absolute.
/// Supply the same 16 KiB SRAM4 image for each beat. No transfers run between calls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Bdma {
    channels: [Channel; 8],
}

impl Bdma {
    /// First of eight consecutive BDMA channel IRQs.
    pub const IRQ_BASE: u8 = 129;

    /// Return a bit per channel whose enabled flags assert its interrupt.
    pub fn pending_irqs(&self) -> u8 {
        let mut mask = 0;
        for (i, ch) in self.channels.iter().enumerate() {
            if ch.ccr & ch.flags != 0 {
                mask |= 1 << i;
            }
        }
        mask
    }

    fn decode(address: u32) -> Result<(usize, u32), RegisterError> {
        if !address.is_multiple_of(4) {
            return Err(RegisterError::Access);
        }
        if (MUX..MUX + 32).contains(&address) {
            return Ok((((address - MUX) / 4) as usize, MUX));
        }
        if !(CCR0..CCR0 + 8 * 0x14).contains(&address) {
            return Err(RegisterError::Access);
        }
        let offset = address - CCR0;
        Ok(((offset / 0x14) as usize, offset % 0x14))
    }

    /// Read ISR, a channel register or DMAMUX2_CxCR. IFCR is write-only.
    pub fn read32(&self, address: u32) -> Result<u32, RegisterError> {
        if address == ISR {
            let mut isr = 0;
            for (i, ch) in self.channels.iter().enumerate() {
                isr |= (ch.flags | u32::from(ch.flags != 0)) << (4 * i);
            }
            return Ok(isr);
        }
        let (i, reg) = Self::decode(address)?;
        let ch = &self.channels[i];
        Ok(match reg {
            0 => ch.ccr,
            4 => ch.remaining,
            8 => ch.peripheral,
            12 => ch.memory,
            MUX => ch.mux,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Write IFCR, a channel register or a direct DMAMUX2 request selector.
    /// Disable the channel before programming bases, counts or routing.
    pub fn write32(&mut self, address: u32, value: u32) -> Result<(), RegisterError> {
        if address == IFCR {
            for (i, ch) in self.channels.iter_mut().enumerate() {
                let clear = value >> (4 * i);
                ch.flags &= if clear & 1 != 0 { 0 } else { !clear };
            }
            return Ok(());
        }
        let (i, reg) = Self::decode(address)?;
        let ch = &mut self.channels[i];
        match reg {
            0 => ch.configure(value)?,
            16 => return Err(RegisterError::Access),
            _ if ch.ccr & EN != 0 => return Err(RegisterError::State),
            4 if value <= 0xffff => {
                ch.remaining = value;
                ch.count = value;
            }
            8 => ch.peripheral = value,
            12 => ch.memory = value,
            MUX if matches!(value, 0 | 9..=14 | 17) => ch.mux = value,
            _ => return Err(RegisterError::Configuration),
        }
        Ok(())
    }

    /// Execute one MEM2MEM beat on the chosen channel. Return false on a modeled bus error
    /// (TEIF set, EN cleared, no memory or count change). A missing beat is a state error.
    pub fn memory_to_memory(
        &mut self,
        channel: u8,
        sram: &mut [u8; 0x4000],
    ) -> Result<bool, RegisterError> {
        let ch = self
            .channels
            .get_mut(usize::from(channel))
            .ok_or(RegisterError::Configuration)?;
        if ch.ccr & (MEM2MEM | EN) != MEM2MEM | EN || ch.remaining == 0 {
            return Err(RegisterError::State);
        }
        let from_memory = ch.ccr & DIR != 0;
        let (Some(src), Some(dst)) = (ch.range(from_memory), ch.range(!from_memory)) else {
            ch.fault();
            return Ok(false);
        };
        let mut data = [0; 4];
        data[..src.len()].copy_from_slice(&sram[src]);
        let width = dst.len();
        sram[dst].copy_from_slice(&data[..width]);
        ch.finish();
        Ok(true)
    }

    // Table 121 and §§29.6.15, 52.7.10–11, 54.7.10–11 and 55.11.8–9.
    fn route(&mut self, request: u8, transmit: bool) -> Result<&mut Channel, RegisterError> {
        let endpoint = match (request, transmit) {
            (9, false) => 0x5800_0c24,
            (10, true) => 0x5800_0c28,
            (11, false) => 0x5800_1430,
            (12, true) => 0x5800_1420,
            (13, false) => 0x5800_1c24,
            (14, true) => 0x5800_1c28,
            (17, false) => 0x5802_6040,
            _ => return Err(RegisterError::Configuration),
        };
        let mut routes = self.channels.iter_mut().filter(|ch| {
            ch.mux == u32::from(request) && ch.ccr & (EN | MEM2MEM) == EN && ch.remaining != 0
        });
        let ch = routes.next().ok_or(RegisterError::State)?;
        if routes.next().is_some()
            || (ch.ccr & DIR != 0) != transmit
            || ch.peripheral & !(ch.peripheral_width() - 1) != endpoint
        {
            return Err(RegisterError::Configuration);
        }
        Ok(ch)
    }

    /// Deliver one RX request and its data. Return false on SRAM4 transfer error.
    /// The caller supplies the endpoint value before any destructive peripheral read.
    pub fn receive(
        &mut self,
        request: u8,
        data: u32,
        sram: &mut [u8; 0x4000],
    ) -> Result<bool, RegisterError> {
        let ch = self.route(request, false)?;
        let Some(dst) = ch.range(true) else {
            ch.fault();
            return Ok(false);
        };
        let width = dst.len();
        let data = data & (u32::MAX >> (32 - 8 * ch.peripheral_width()));
        sram[dst].copy_from_slice(&data.to_le_bytes()[..width]);
        ch.finish();
        Ok(true)
    }

    /// Service one TX request. Return the low data bits for the endpoint, or None on TEIF.
    pub fn transmit(
        &mut self,
        request: u8,
        sram: &[u8; 0x4000],
    ) -> Result<Option<u32>, RegisterError> {
        let ch = self.route(request, true)?;
        let Some(src) = ch.range(true) else {
            ch.fault();
            return Ok(None);
        };
        let mut data = [0; 4];
        data[..src.len()].copy_from_slice(&sram[src]);
        ch.finish();
        Ok(Some(
            u32::from_le_bytes(data) & (u32::MAX >> (32 - 8 * ch.peripheral_width())),
        ))
    }
}
