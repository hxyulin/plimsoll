//! RM0468 Rev 3 §§36.3.5–8, 36.3.10–11, 36.4 and 36.5.1–11.

use super::RegisterError;

const CAPTURE: u32 = 1;
const SNAPSHOT: u32 = 2;
const CROP: u32 = 4;
const ENABLE: u32 = 1 << 14;
const FRAME: u32 = 1;
const OVR: u32 = 2;
const VSYNC: u32 = 8;
const LINE: u32 = 16;

/// Hardware-synchronized DCMI at 0x4802_0000 with an eight-word FIFO.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dcmi {
    cr: u32,
    sync: u32,
    ris: u32,
    ier: u32,
    escr: u32,
    esur: u32,
    start: u32,
    size: u32,
    fifo: std::collections::VecDeque<u32>,
}

impl Dcmi {
    /// Shared DCMI/PSSI interrupt number.
    pub const IRQ: u8 = 78;

    /// Whether any enabled raw interrupt is pending.
    pub fn interrupt_pending(&self) -> bool {
        self.ris & self.ier != 0
    }

    /// Read an aligned word. DR consumes the oldest word and fails if the FIFO is empty.
    pub fn read32(&mut self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.cr,
            4 => self.sync | (u32::from(!self.fifo.is_empty()) << 2),
            8 => self.ris,
            0x0c => self.ier,
            0x10 => self.ris & self.ier,
            0x18 => self.escr,
            0x1c => self.esur,
            0x20 => self.start,
            0x24 => self.size,
            0x28 => self.fifo.pop_front().ok_or(RegisterError::State)?,
            _ => return Err(RegisterError::Access),
        })
    }

    /// Write an aligned word. Only IER, ICR and capture control can change while capturing.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let mask = match offset {
            0 => 0x4ce7,
            0x0c | 0x14 => 0x1f,
            0x18 | 0x1c => u32::MAX,
            0x20 => 0x1fff_3fff,
            0x24 => 0x3fff_3fff,
            _ => return Err(RegisterError::Access),
        };
        if value & !mask != 0 {
            return Err(RegisterError::Configuration);
        }
        match offset {
            0x0c => self.ier = value,
            0x14 => self.ris &= !value,
            0 => {
                if value & (ENABLE | CAPTURE) == CAPTURE
                    || (self.cr & value & CAPTURE != 0 && self.cr != value)
                {
                    return Err(RegisterError::State);
                }
                if value & ENABLE == 0 {
                    self.fifo.clear();
                    self.sync = 0;
                }
                self.cr = value;
            }
            _ if self.cr & CAPTURE != 0 => return Err(RegisterError::State),
            0x18 => self.escr = value,
            0x1c => self.esur = value,
            0x20 => self.start = value,
            0x24 => self.size = value,
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Sample physical sync pin levels between frames using HSPOL and VSPOL.
    pub fn set_sync_levels(&mut self, hsync: bool, vsync: bool) {
        if self.cr & ENABLE != 0 {
            let active = u32::from(hsync == (self.cr & 0x40 != 0))
                | (u32::from(vsync == (self.cr & 0x80 != 0)) << 1);
            let edges = active & !self.sync;
            if edges & 1 != 0 {
                self.ris |= LINE;
            }
            if edges & 2 != 0 {
                self.ris |= VSYNC;
            }
            self.sync = active;
        }
    }

    /// Deliver one raster without intervening DR reads. Supply one byte per 8-bit pixel or
    /// a little-endian halfword per 10/12/14-bit pixel. Unconnected high bits are ignored.
    /// Reject malformed dimensions or partial output words before capture. FIFO overrun
    /// discards the frame and resets the FIFO (§36.3.10). Both sync signals end active.
    pub fn feed_frame(
        &mut self,
        width: usize,
        height: usize,
        bytes: &[u8],
    ) -> Result<(), RegisterError> {
        if self.cr & CAPTURE == 0 {
            return Err(RegisterError::State);
        }
        let bits = 8 + 2 * (self.cr >> 10 & 3);
        let stride = if bits == 8 { 1 } else { 2 };
        if !(1..=2048).contains(&width)
            || !(1..=2048).contains(&height)
            || bytes.len() != width * height * stride
        {
            return Err(RegisterError::Configuration);
        }
        let (x, y, columns, rows) = if self.cr & CROP != 0 {
            let x = (self.start & 0x3fff) as usize;
            let y = (self.start >> 16) as usize;
            let columns = (self.size & 0x3fff) as usize + 1;
            let rows = (self.size >> 16) as usize + 1;
            if !(columns * stride).is_multiple_of(4) {
                return Err(RegisterError::Configuration);
            }
            (
                x,
                y,
                columns.min(width.saturating_sub(x)),
                rows.min(height.saturating_sub(y)),
            )
        } else {
            (0, 0, width, height)
        };
        let len = columns * rows * stride;
        if !len.is_multiple_of(4) {
            return Err(RegisterError::Configuration);
        }
        self.sync = 3;
        self.ris |= LINE | VSYNC;
        if self.cr & SNAPSHOT != 0 {
            self.cr &= !CAPTURE;
        }
        if self.fifo.len() + len / 4 > 8 {
            self.fifo.clear();
            self.ris |= OVR;
            return Ok(());
        }
        let mut word = 0;
        let mut shift = 0;
        for row in y..y + rows {
            for col in x..x + columns {
                let i = (row * width + col) * stride;
                let mut pixel = u32::from(bytes[i]);
                if stride == 2 {
                    pixel |= u32::from(bytes[i + 1]) << 8;
                }
                word |= (pixel & ((1 << bits) - 1)) << shift;
                shift += stride * 8;
                if shift == 32 {
                    self.fifo.push_back(word);
                    word = 0;
                    shift = 0;
                }
            }
        }
        self.ris |= FRAME;
        Ok(())
    }
}
