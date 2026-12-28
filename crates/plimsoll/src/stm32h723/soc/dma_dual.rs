//! RM0468 Rev 3 §§2.1–2, 15.3–5, 17.4–6 and Tables 98, 108, 118, 140.
use super::RegisterError;
use RegisterError::{Access, Configuration, State};

const EN: u32 = 1;
const TX: u32 = 1 << 6;
const M2M: u32 = 2 << 6;
const DIR: u32 = 3 << 6;
const CIRC: u32 = 1 << 8;
const PINC: u32 = 1 << 9;
const MINC: u32 = 1 << 10;
const PSIZE_SHIFT: u32 = 11;
const MSIZE_SHIFT: u32 = 13;
const PL_SHIFT: u32 = 16;
const DBM: u32 = 1 << 18;
const CT: u32 = 1 << 19;
const TRBUFF: u32 = 1 << 20;
const PBURST_SHIFT: u32 = 21;
const MBURST_SHIFT: u32 = 23;
const FTH: u32 = 3;
const DMDIS: u32 = 1 << 2;
const FS: u32 = 7 << 3;
const FEIE: u32 = 1 << 7;
const FEIF: u32 = 1;
const FIFO_SIZE: usize = 16;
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
    /// Fetch one, two, or four bytes from a DMA source.
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool;
    /// Store one, two, or four bytes at a DMA destination.
    fn write(&mut self, addr: u32, src: &[u8]) -> bool;
}

#[derive(Clone, Copy, Debug)]
struct Stream {
    mux: u32,
    cr: u32,
    par: u32,
    memory: [u32; 2],
    mem_offset: u32,
    count: u32,
    left: u32,
    flags: u32,
    fcr: u32,
    fifo: [u8; FIFO_SIZE],
    fifo_len: usize,
    stopping: bool,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            mux: 0,
            cr: 0,
            par: 0,
            memory: [0; 2],
            mem_offset: 0,
            count: 0,
            left: 0,
            flags: 0,
            fcr: 1,
            fifo: [0; FIFO_SIZE],
            fifo_len: 0,
            stopping: false,
        }
    }
}

fn width(cr: u32, shift: u32) -> usize {
    1 << (cr >> shift & 3)
}

fn burst_beats(cr: u32, shift: u32) -> u32 {
    [1, 4, 8, 16][(cr >> shift & 3) as usize]
}

fn dma_address(addr: u32, width: usize, source: bool) -> bool {
    // Default AXI/ITCM split. DS13313 Rev 5 §3.3.2. TCM has no DMA1/2 path.
    let ram = matches!(
        addr,
        0x2400_0000..=0x2404_ffff | 0x3000_0000..=0x3000_7fff | 0x3800_0000..=0x3800_3fff
    );
    let flash = source && (0x0800_0000..0x0810_0000).contains(&addr);
    (ram || flash) && addr.is_multiple_of(width as u32)
}

impl Stream {
    fn enabled(&self) -> bool {
        self.cr & EN != 0
    }

    fn request(&self) -> u8 {
        if self.enabled() && !self.stopping && self.cr & DIR != M2M {
            self.mux as u8
        } else {
            0
        }
    }

    fn psize(&self) -> usize {
        width(self.cr, PSIZE_SHIFT)
    }

    fn msize(&self) -> usize {
        width(self.cr, MSIZE_SHIFT)
    }

    fn target(&self) -> usize {
        usize::from(self.cr & (DBM | CT) == (DBM | CT))
    }

    fn threshold(&self) -> usize {
        ((self.fcr & FTH) as usize + 1) * 4
    }

    fn fifo_status(&self) -> u32 {
        let status = match self.fifo_len {
            0 => 4,
            FIFO_SIZE => 5,
            len => len as u32 / 4,
        };
        self.fcr | (status << 3)
    }

    fn check_mode(&self, cr: u32) -> Result<(), RegisterError> {
        let psize = width(cr, PSIZE_SHIFT);
        let msize = width(cr, MSIZE_SHIFT);
        let pburst = burst_beats(cr, PBURST_SHIFT) as usize;
        let mburst = burst_beats(cr, MBURST_SHIFT) as usize;
        if cr & DIR == M2M && cr & (CIRC | DBM) != 0 {
            return Err(Configuration);
        }
        if self.fcr & DMDIS == 0 && cr & DIR != M2M {
            if psize != msize || pburst != 1 || mburst != 1 {
                return Err(Configuration);
            }
        } else {
            // RM0468 §15.3.14 and Table 108. The threshold holds whole memory bursts.
            let peripheral_bytes = pburst * psize;
            if !self.threshold().is_multiple_of(mburst * msize)
                || peripheral_bytes > FIFO_SIZE
                || (peripheral_bytes == FIFO_SIZE && self.threshold() == 12)
            {
                return Err(Configuration);
            }
        }
        Ok(())
    }

    fn configure(&mut self, mut value: u32) -> Result<(), RegisterError> {
        let protected = (3 << MBURST_SHIFT)
            | (3 << PBURST_SHIFT)
            | CT
            | DBM
            | (3 << PL_SHIFT)
            | (3 << MSIZE_SHIFT)
            | (3 << PSIZE_SHIFT)
            | MINC
            | PINC
            | DIR;
        let supported = protected | CIRC | TRBUFF | 0x1f;
        if value & !supported != 0
            || value & DIR == DIR
            || width(value, PSIZE_SHIFT) > 4
            || width(value, MSIZE_SHIFT) > 4
        {
            return Err(Configuration);
        }
        self.check_mode(value)?;
        if self.enabled() {
            value = (value & !protected) | (self.cr & protected);
            self.check_mode(value)?;
            if self.stopping || value & EN == 0 {
                if self.cr & DIR == TX {
                    self.fifo_len = 0;
                }
                if self.fifo_len == 0 {
                    self.flags |= TCIF;
                } else {
                    // RM0468 §15.3.16. Stop granting requests while EN reports the drain.
                    self.stopping = true;
                    value |= EN;
                }
            }
        } else if value & EN != 0 {
            if self.flags != 0 {
                return Err(State);
            }
            if self.count == 0 {
                return Err(Configuration);
            }
            // RM0468 §15.5.10. Hardware selects FIFO mode for memory-to-memory.
            if value & DIR == M2M {
                self.fcr |= DMDIS;
            }
            self.left = self.count;
            self.mem_offset = 0;
        }
        self.cr = value;
        Ok(())
    }

    fn peripheral_address(&self) -> Option<u32> {
        let offset = if self.cr & PINC != 0 {
            (self.count - self.left) * self.psize() as u32
        } else {
            0
        };
        self.par.checked_add(offset)
    }

    fn memory_address(&self, source: bool) -> Option<u32> {
        let addr = self.memory[self.target()].checked_add(self.mem_offset)?;
        dma_address(addr, self.msize(), source).then_some(addr)
    }

    fn advance_memory(&mut self) {
        if self.cr & MINC != 0 {
            self.mem_offset += self.msize() as u32;
        }
    }

    fn read_memory(&mut self, dst: &mut [u8], mem: &mut impl DmaMemory) -> bool {
        let ok = self.memory_address(true).is_some_and(|a| mem.read(a, dst));
        if ok {
            self.advance_memory();
        }
        ok
    }

    fn write_memory(&mut self, src: &[u8], mem: &mut impl DmaMemory) -> bool {
        let ok = self
            .memory_address(false)
            .is_some_and(|a| mem.write(a, src));
        if ok {
            self.advance_memory();
        }
        ok
    }

    fn drain_fifo(&mut self, mem: &mut impl DmaMemory) -> bool {
        let msize = self.msize();
        for offset in (0..self.fifo_len).step_by(msize) {
            let valid = msize.min(self.fifo_len - offset);
            // A final short word is still a full-width write. Model unused lanes as zero.
            let mut word = [0; 4];
            word[..valid].copy_from_slice(&self.fifo[offset..offset + valid]);
            if !self.write_memory(&word[..msize], mem) {
                return false;
            }
        }
        self.fifo_len = 0;
        true
    }

    fn store_beat(&mut self, data: &[u8], mem: &mut impl DmaMemory) -> bool {
        if self.fcr & DMDIS == 0 {
            return self.write_memory(data, mem);
        }
        let end = self.fifo_len + data.len();
        self.fifo[self.fifo_len..end].copy_from_slice(data);
        self.fifo_len = end;
        (end < self.threshold() && self.left != 1) || self.drain_fifo(mem)
    }

    fn load_beat(&mut self, dst: &mut [u8], mem: &mut impl DmaMemory) -> bool {
        if self.fcr & DMDIS == 0 {
            return self.read_memory(dst, mem);
        }
        if self.fifo_len < dst.len() {
            let target = self.threshold().min(self.left as usize * self.psize());
            let msize = self.msize();
            while self.fifo_len < target {
                let mut word = [0; 4];
                if !self.read_memory(&mut word[..msize], mem) {
                    return false;
                }
                // The last read may include lanes beyond the programmed transfer.
                let valid = msize.min(self.left as usize * self.psize() - self.fifo_len);
                let end = self.fifo_len + valid;
                self.fifo[self.fifo_len..end].copy_from_slice(&word[..valid]);
                self.fifo_len = end;
            }
        }
        dst.copy_from_slice(&self.fifo[..dst.len()]);
        self.fifo.copy_within(dst.len()..self.fifo_len, 0);
        self.fifo_len -= dst.len();
        true
    }

    fn delivered(&self) -> u32 {
        let accepted = self.count - self.left;
        if self.cr & DIR == TX {
            accepted
        } else {
            accepted - (self.fifo_len / self.psize()) as u32
        }
    }

    fn flag_half_transfer(&mut self, before: u32) {
        // Verified on STM32H723VG Rev Z: NDTR = 1 raises both HTIF and TCIF (0x30).
        let half = self.count.div_ceil(2);
        if before < half && half <= self.delivered() {
            self.flags |= HTIF;
        }
    }

    fn fault(&mut self) {
        self.flags |= TEIF;
        self.cr &= !EN;
        self.fifo_len = 0;
        self.stopping = false;
    }

    fn finish_beat(&mut self, before: u32, success: bool) {
        if !success {
            self.fault();
            return;
        }
        self.left -= 1;
        self.flag_half_transfer(before);
        if self.left == 0 {
            self.flags |= TCIF;
            if self.cr & (CIRC | DBM) != 0 {
                if self.cr & DBM != 0 {
                    self.cr ^= CT;
                }
                self.left = self.count;
                self.mem_offset = 0;
            } else {
                self.cr &= !EN;
            }
        }
    }
}

/// DMA1 and DMA2. Global stream numbers match DMAMUX1 channel indices.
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
            28 => s.memory[0],
            32 => s.memory[1],
            36 => s.fifo_status(),
            0x800 => s.mux,
            _ => return Err(Access),
        })
    }

    /// Program a stream or clear sticky flags.
    ///
    /// Call [`Self::pump_flush`] to complete a stop when data remains buffered for memory.
    /// EN stays set until that drain finishes.
    ///
    /// # Errors
    ///
    /// Rejects unsupported or gated registers, invalid settings, duplicate active requests,
    /// and writes to the active double-buffer address.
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
            20 | 24 if s.enabled() => return Ok(()),
            28 | 32 => {
                let target = ((reg - 28) / 4) as usize;
                if s.enabled() {
                    if s.cr & DBM == 0 {
                        return Ok(());
                    }
                    if target == s.target() {
                        return Err(State);
                    }
                }
                s.memory[target] = value;
            }
            20 if value <= 65535 => {
                s.count = value;
                s.left = value;
            }
            24 => s.par = value,
            36 if value & !(FEIE | FS | DMDIS | FTH) == 0 => {
                let mode = if s.enabled() { s.fcr } else { value };
                s.fcr = (value & FEIE) | (mode & (DMDIS | FTH));
                s.check_mode(s.cr)?;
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
            if s.cr & TRBUFF == 0 || s.psize() != 1 || (s.cr & DIR == TX) != tx || s.par != par {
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
        self.streams[i].cr >> PL_SHIFT & 3
    }

    fn endpoint(
        &mut self,
        request: u8,
        par: u32,
        width: usize,
        dir: u32,
    ) -> Result<Option<&mut Stream>, RegisterError> {
        if !matches!(width, 1 | 2 | 4) || !par.is_multiple_of(width as u32) {
            return Err(Configuration);
        }
        let Some(i) = self.stream_for(request) else {
            return Ok(None);
        };
        let s = &mut self.streams[i];
        if s.peripheral_address() != Some(par) || s.psize() != width || s.cr & DIR != dir {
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
        if !matches!(width, 1 | 2) || (width == 1 && data > 255) {
            return Err(Configuration);
        }
        self.receive_beat(
            request,
            par,
            &data.to_le_bytes()[..usize::from(width)],
            memory,
        )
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
        if !matches!(width, 1 | 2) {
            return Err(Configuration);
        }
        let mut data = [0; 2];
        let ok = self.transmit_beat(request, par, &mut data[..usize::from(width)], memory)?;
        Ok(ok.then_some(u16::from_le_bytes(data)))
    }

    /// Grant one little-endian peripheral beat into memory.
    ///
    /// The address is the current peripheral address, including any PINC offset.
    /// A true result consumes the item even if the memory store raises TEIF.
    ///
    /// # Errors
    ///
    /// Rejects invalid widths and unaligned addresses. A live request must match the
    /// stream's direction, peripheral address and peripheral width.
    pub fn receive_beat(
        &mut self,
        request: u8,
        peripheral: u32,
        data: &[u8],
        mem: &mut impl DmaMemory,
    ) -> Result<bool, RegisterError> {
        let Some(s) = self.endpoint(request, peripheral, data.len(), 0)? else {
            return Ok(false);
        };
        let before = s.delivered();
        let ok = s.store_beat(data, mem);
        s.finish_beat(before, ok);
        Ok(true)
    }

    /// Fetch one little-endian peripheral beat from memory.
    ///
    /// The address is the current peripheral address, including any PINC offset.
    /// Leaves `dst` intact when no stream requests the beat or a read raises TEIF.
    ///
    /// # Errors
    ///
    /// Rejects invalid widths and unaligned addresses. A live request must match the
    /// stream's direction, peripheral address and peripheral width.
    pub fn transmit_beat(
        &mut self,
        request: u8,
        peripheral: u32,
        dst: &mut [u8],
        mem: &mut impl DmaMemory,
    ) -> Result<bool, RegisterError> {
        let Some(s) = self.endpoint(request, peripheral, dst.len(), TX)? else {
            return Ok(false);
        };
        let before = s.delivered();
        let mut data = [0; 4];
        let ok = s.load_beat(&mut data[..dst.len()], mem);
        if ok {
            dst.copy_from_slice(&data[..dst.len()]);
        }
        s.finish_beat(before, ok);
        Ok(ok)
    }

    /// Grant one source beat or burst to the highest-priority memory-to-memory stream.
    ///
    /// Equal priorities favor the lowest global stream number. Returns true for a grant,
    /// including one that raises TEIF. Each memory callback handles a single aligned access.
    pub fn pump_m2m(&mut self, mem: &mut impl DmaMemory) -> bool {
        let stream = (0..self.streams.len())
            .filter(|&i| {
                let s = &self.streams[i];
                self.clocked(i) && !s.stopping && s.cr & (DIR | EN) == (M2M | EN)
            })
            .max_by_key(|&i| (self.priority(i), core::cmp::Reverse(i)));
        let Some(i) = stream else {
            return false;
        };
        let s = &mut self.streams[i];
        let burst = burst_beats(s.cr, PBURST_SHIFT);
        let beats = if s.left >= burst { burst } else { 1 };
        let mut word = [0; 4];
        let width = s.psize();
        for _ in 0..beats {
            let before = s.delivered();
            let ok = s
                .peripheral_address()
                .is_some_and(|a| dma_address(a, width, true) && mem.read(a, &mut word[..width]))
                && s.store_beat(&word[..width], mem);
            s.finish_beat(before, ok);
            if !ok {
                break;
            }
        }
        true
    }

    /// Finish stopping one stream by draining its FIFO to memory in global stream order.
    ///
    /// Returns true if a flush was serviced. The flush clears EN, preserves NDTR, and
    /// raises TCIF when complete or TEIF on a bus fault.
    pub fn pump_flush(&mut self, mem: &mut impl DmaMemory) -> bool {
        let Some(i) =
            (0..self.streams.len()).find(|&i| self.clocked(i) && self.streams[i].stopping)
        else {
            return false;
        };
        let s = &mut self.streams[i];
        let before = s.delivered();
        if s.drain_fifo(mem) {
            s.flag_half_transfer(before);
            s.flags |= TCIF;
            s.cr &= !EN;
            s.stopping = false;
        } else {
            s.fault();
        }
        true
    }

    /// Report an external FIFO overrun or underrun for a live peripheral request.
    ///
    /// Returns true if the request is routed. The flag does not consume a beat or stop
    /// the stream. Explicit stimuli can model bus delays between synchronous grants.
    pub fn signal_fifo_error(&mut self, request: u8) -> bool {
        let Some(i) = self.stream_for(request) else {
            return false;
        };
        self.streams[i].flags |= FEIF;
        true
    }

    /// Iterate asserted stream IRQs in global stream order.
    pub fn pending_irqs(&self) -> impl Iterator<Item = u16> + '_ {
        self.streams.iter().enumerate().filter_map(|(i, s)| {
            let transfer_irq = s.flags & (s.cr << 1) & (TCIF | HTIF | TEIF) != 0;
            let fifo_irq = s.flags & FEIF != 0 && s.fcr & FEIE != 0;
            (self.clocked(i) && (transfer_irq || fifo_irq)).then_some(IRQS[i])
        })
    }
}
