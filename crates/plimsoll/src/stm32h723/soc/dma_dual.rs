//! RM0468 Rev 3 §§2.1–2, 15.3–5, 17.4–6 and Tables 98, 118, 140.
use super::RegisterError;
use RegisterError::{Access, Configuration, State};

const EN: u32 = 1;
const TX: u32 = 1 << 6;
const CIRC: u32 = 1 << 8;
const MINC: u32 = 1 << 10;
const HALF: u32 = (1 << 11) | (1 << 13);
const TEIF: u32 = 8;
const HTIF: u32 = 16;
const TCIF: u32 = 32;
const SHIFTS: [u32; 4] = [0, 6, 16, 22];
pub(super) const IRQS: [u16; 16] = [
    11, 12, 13, 14, 15, 16, 17, 47, 56, 57, 58, 59, 60, 68, 69, 70,
];

/// Board memory callbacks for one little-endian DMA beat.
/// Return false without writing any bytes when the mapping is absent.
pub trait DmaMemory {
    /// Fetch one byte or halfword for a memory-to-peripheral request.
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool;
    /// Store one byte or halfword from a peripheral.
    fn write(&mut self, addr: u32, src: &[u8]) -> bool;
}

#[derive(Clone, Copy, Debug)]
struct Stream {
    mux: u32,
    cr: u32,
    par: u32,
    base: u32,
    count: u32,
    left: u32,
    flags: u32,
    fcr: u32,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            mux: 0,
            cr: 0,
            par: 0,
            base: 0,
            count: 0,
            left: 0,
            flags: 0,
            fcr: 0x21,
        }
    }
}

impl Stream {
    fn request(&self) -> u8 {
        if self.cr & EN != 0 { self.mux as u8 } else { 0 }
    }

    fn width(&self) -> u32 {
        if self.cr & HALF != 0 { 2 } else { 1 }
    }

    fn configure(&mut self, mut value: u32) -> Result<(), RegisterError> {
        let protected = 0x3_0000 | HALF | MINC | TX;
        if value & !(protected | CIRC | 0x10_001f) != 0 || !matches!(value & HALF, 0 | HALF) {
            return Err(Configuration);
        }
        if self.cr & EN != 0 {
            value = (value & !protected) | (self.cr & protected);
            if value & EN == 0 {
                self.flags |= TCIF;
            }
        } else if value & EN != 0 {
            if self.flags != 0 {
                return Err(State);
            }
            if self.count == 0 {
                return Err(Configuration);
            }
            self.left = self.count;
        }
        self.cr = value;
        Ok(())
    }

    fn address(&self) -> Option<u32> {
        let offset = if self.cr & MINC != 0 {
            (self.count - self.left) * self.width()
        } else {
            0
        };
        let addr = self.base.checked_add(offset)?;
        // Default AXI/ITCM split. DS13313 Rev 5 §3.3.2. TCM has no DMA1/2 path.
        let ram = matches!(
            addr,
            0x2400_0000..=0x2404_ffff | 0x3000_0000..=0x3000_7fff | 0x3800_0000..=0x3800_3fff
        );
        let flash = self.cr & TX != 0 && (0x0800_0000..0x0810_0000).contains(&addr);
        ((ram || flash) && addr.is_multiple_of(self.width())).then_some(addr)
    }

    fn finish(&mut self, success: bool) {
        if !success {
            self.flags |= TEIF;
            self.cr &= !EN;
            return;
        }
        self.left -= 1;
        if self.left != 0 && self.count - self.left == self.count / 2 {
            self.flags |= HTIF;
        }
        if self.left == 0 {
            self.flags |= TCIF;
            if self.cr & CIRC != 0 {
                self.left = self.count;
            } else {
                self.cr &= !EN;
            }
        }
    }
}

/// DMA1 and DMA2 in direct mode. Global stream numbers match DMAMUX1 channel indices.
/// Both controllers are clocked in isolation. The SoC supplies AHB1 gating.
#[derive(Clone, Debug)]
pub struct DmaController {
    streams: [Stream; 16],
    clocks: u32,
}

impl Default for DmaController {
    fn default() -> Self {
        Self {
            streams: Default::default(),
            clocks: 3,
        }
    }
}

impl DmaController {
    pub(super) fn clock(&mut self, enable: u32, reset: u32) {
        self.clocks = enable & !reset & 3;
        for (i, s) in self.streams.iter_mut().enumerate() {
            if reset & (1 << (i / 8)) != 0 {
                *s = Stream::default()
            }
        }
    }

    fn clocked(&self, index: usize) -> bool {
        self.clocks & (1 << (index / 8)) != 0
    }

    fn decode(&self, addr: u32) -> Result<(usize, u32), RegisterError> {
        if !addr.is_multiple_of(4) {
            return Err(Access);
        }
        let (i, reg) = match addr {
            0x4002_0800..=0x4002_083c => (((addr >> 2) & 15) as usize, 0x800),
            0x4002_0000..=0x4002_07ff => {
                let base = (addr >> 10 & 1) as usize * 8;
                match addr & 1023 {
                    off @ 0..=12 => (base + (off & 4) as usize, off & 8),
                    off @ 16..=207 => (base + ((off - 16) / 24) as usize, 16 + (off - 16) % 24),
                    _ => return Err(Access),
                }
            }
            _ => return Err(Access),
        };
        if !self.clocked(i) {
            return Err(State);
        }
        Ok((i, reg))
    }

    /// Read one absolute register word. Reject gated or unsupported accesses.
    pub fn read32(&self, addr: u32) -> Result<u32, RegisterError> {
        let (i, reg) = self.decode(addr)?;
        let s = &self.streams[i];
        Ok(match reg {
            0 => SHIFTS.iter().enumerate().fold(0, |flags, (j, shift)| {
                flags | self.streams[i + j].flags << shift
            }),
            16 => s.cr,
            20 => s.left,
            24 => s.par,
            28 => s.base,
            36 => s.fcr,
            0x800 => s.mux,
            _ => return Err(Access),
        })
    }

    /// Program a stream or clear sticky flags. Reject unsupported modes and duplicate
    /// active request IDs before committing the new configuration.
    pub fn write32(&mut self, addr: u32, value: u32) -> Result<(), RegisterError> {
        let (i, reg) = self.decode(addr)?;
        let mut s = self.streams[i];
        match reg {
            8 => {
                if value & !0x0f7d_0f7d != 0 {
                    return Err(Configuration);
                }
                for (j, shift) in SHIFTS.iter().enumerate() {
                    self.streams[i + j].flags &= !(value >> shift)
                }
                return Ok(());
            }
            16 => s.configure(value)?,
            20 | 24 | 28 if s.cr & EN != 0 => return Ok(()),
            20 if value <= 65535 => {
                s.count = value;
                s.left = value;
            }
            24 => s.par = value,
            28 => s.base = value,
            36 if value & !0xbb == 0 => {
                s.fcr = 0x20 | (value & 128) | if s.cr & EN == 0 { value & 3 } else { s.fcr & 3 };
            }
            0x800
                if value & !0x2ff == 0
                    && value & 255 <= 137
                    && !matches!(value & 255, 54 | 76 | 77 | 89 | 95..=100 | 113) =>
            {
                s.mux = value
            }
            20 | 36 | 0x800 => return Err(Configuration),
            _ => return Err(Access),
        }
        let id = s.request();
        // ES0491 Rev 9 §2.5.1. Serial transfers require TRBUFF. Check both
        // activation and live mux changes before committing the candidate stream.
        if let Some(p) = super::serial_bank::PORTS
            .iter()
            .find(|p| id == p.rx || id == p.rx + 1)
        {
            let tx = id != p.rx;
            let par = p.base + if tx { 40 } else { 36 };
            if s.cr & (1 << 20) == 0 || s.width() != 1 || (s.cr & TX != 0) != tx || s.par != par {
                return Err(Configuration);
            }
        }
        if id != 0
            && self
                .streams
                .iter()
                .enumerate()
                .any(|(j, t)| i != j && t.request() == id)
        {
            return Err(State);
        }
        self.streams[i] = s;
        Ok(())
    }

    /// Find a live, clocked stream by DMAMUX request number.
    pub fn stream_for(&self, request: u8) -> Option<usize> {
        (0..16).find(|&i| request != 0 && self.clocked(i) && self.streams[i].request() == request)
    }

    pub(super) fn priority(&self, i: usize) -> u32 {
        self.streams[i].cr >> 16 & 3
    }

    fn endpoint(
        &mut self,
        request: u8,
        par: u32,
        width: u8,
        dir: u32,
    ) -> Result<Option<&mut Stream>, RegisterError> {
        if !matches!(width, 1 | 2) || !par.is_multiple_of(width.into()) {
            return Err(Configuration);
        }
        let Some(i) = self.stream_for(request) else {
            return Ok(None);
        };
        let s = &mut self.streams[i];
        if s.par != par || s.width() != u32::from(width) || s.cr & TX != dir {
            return Err(Configuration);
        }
        Ok(Some(s))
    }

    /// Grant a peripheral-to-memory request of width 1 or 2. A true result consumes
    /// the peripheral item even when the store raises TEIF. Reject mismatched endpoints.
    pub fn receive(
        &mut self,
        request: u8,
        par: u32,
        width: u8,
        data: u16,
        memory: &mut impl DmaMemory,
    ) -> Result<bool, RegisterError> {
        if width == 1 && data > 255 {
            return Err(Configuration);
        }
        let Some(s) = self.endpoint(request, par, width, 0)? else {
            return Ok(false);
        };
        let ok = s
            .address()
            .is_some_and(|a| memory.write(a, &data.to_le_bytes()[..width as usize]));
        s.finish(ok);
        Ok(true)
    }

    /// Fetch a byte or halfword. Missing requests and failed reads return None.
    /// A failed read sets TEIF. A mismatched endpoint is rejected before the grant.
    pub fn transmit(
        &mut self,
        request: u8,
        par: u32,
        width: u8,
        memory: &mut impl DmaMemory,
    ) -> Result<Option<u16>, RegisterError> {
        let Some(s) = self.endpoint(request, par, width, TX)? else {
            return Ok(None);
        };
        let mut bytes = [0; 2];
        let ok = s
            .address()
            .is_some_and(|a| memory.read(a, &mut bytes[..width as usize]));
        s.finish(ok);
        Ok(ok.then_some(u16::from_le_bytes(bytes)))
    }

    /// Iterate asserted stream IRQs in global stream order.
    pub fn pending_irqs(&self) -> impl Iterator<Item = u16> + '_ {
        self.streams.iter().enumerate().filter_map(|(i, s)| {
            (self.clocked(i) && s.flags & (s.cr << 1) & (TCIF | HTIF | TEIF) != 0)
                .then_some(IRQS[i])
        })
    }
}
