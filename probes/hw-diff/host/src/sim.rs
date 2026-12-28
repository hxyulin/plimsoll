//! Keel + Plimsoll reference simulator running the exact same `guest.bin` image.

use keel_thumb_interp::{Bus, Cpu, Fault};
use plimsoll::stm32h723::{DataCache, DmaMemory, Exception, RegisterError, Stm32h723};

use crate::protocol::{BUILD_ID, MAGIC, MAILBOX, MailboxHeader, PAYLOAD, bytes_to_words, crc32};

const ITCM_BASE: u32 = 0x0000_0000;
const ITCM_LEN: usize = 0x1_0000;
const FLASH_BASE: u32 = 0x0800_0000;
const DTCM_BASE: u32 = 0x2000_0000;
const DTCM_LEN: usize = 0x2_0000;
const AXI_BASE: u32 = 0x2400_0000;
const AXI_LEN: usize = 0x1_0000;
const SRAM1_BASE: u32 = 0x3000_0000;
const SRAM1_LEN: usize = 0x4000;

struct BackingRam {
    axi: Vec<u8>,
    sram1: Vec<u8>,
    dtcm: Vec<u8>,
}

impl BackingRam {
    fn new() -> Self {
        Self {
            axi: vec![0; AXI_LEN],
            sram1: vec![0; SRAM1_LEN],
            dtcm: vec![0; DTCM_LEN],
        }
    }

    fn slice(&self, addr: u32, len: usize) -> Option<&[u8]> {
        for (base, mem) in [
            (AXI_BASE, self.axi.as_slice()),
            (SRAM1_BASE, self.sram1.as_slice()),
            (DTCM_BASE, self.dtcm.as_slice()),
        ] {
            let off = addr.wrapping_sub(base) as usize;
            if let Some(s) = mem.get(off..off + len) {
                return Some(s);
            }
        }
        None
    }

    fn slice_mut(&mut self, addr: u32, len: usize) -> Option<&mut [u8]> {
        for (base, mem) in [
            (AXI_BASE, self.axi.as_mut_slice()),
            (SRAM1_BASE, self.sram1.as_mut_slice()),
            (DTCM_BASE, self.dtcm.as_mut_slice()),
        ] {
            let off = addr.wrapping_sub(base) as usize;
            if let Some(s) = mem.get_mut(off..off + len) {
                return Some(s);
            }
        }
        None
    }
}

impl DmaMemory for BackingRam {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> bool {
        let Some(src) = self.slice(addr, dst.len()) else {
            return false;
        };
        dst.copy_from_slice(src);
        true
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> bool {
        let Some(dst) = self.slice_mut(addr, src.len()) else {
            return false;
        };
        dst.copy_from_slice(src);
        true
    }
}

struct SimBoard {
    flash: Vec<u8>,
    itcm: Vec<u8>,
    ram: BackingRam,
    soc: Stm32h723,
    cache: DataCache,
    cpacr: u32,
    shcsr: u32,
}

impl SimBoard {
    fn new(flash: Vec<u8>) -> Self {
        Self {
            flash,
            itcm: vec![0; ITCM_LEN],
            ram: BackingRam::new(),
            soc: Stm32h723::default(),
            cache: DataCache::new(),
            cpacr: 0,
            shcsr: 0,
        }
    }

    fn fetch_slice(&self, pc: u32) -> Option<&[u8]> {
        if let Some(off) = pc.checked_sub(FLASH_BASE) {
            let i = off as usize;
            if i < self.flash.len() {
                return Some(&self.flash[i..]);
            }
        }
        if let Some(off) = pc.checked_sub(ITCM_BASE) {
            let i = off as usize;
            if i < self.itcm.len() {
                return Some(&self.itcm[i..]);
            }
        }
        None
    }

    fn cacheable_ram(addr: u32, len: usize) -> bool {
        let end = addr.wrapping_add(len as u32);
        (addr >= AXI_BASE && end <= AXI_BASE + AXI_LEN as u32)
            || (addr >= SRAM1_BASE && end <= SRAM1_BASE + SRAM1_LEN as u32)
    }

    fn mmio_read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        match (addr, dst.len()) {
            (0x5c00_1000, 4) => {
                dst.copy_from_slice(&0x1001_6483u32.to_le_bytes());
                return Ok(());
            }
            (0xe000_ed00, 4) => {
                dst.copy_from_slice(&0x411f_c272u32.to_le_bytes());
                return Ok(());
            }
            (0x1ff1_e880, 4) => {
                dst.copy_from_slice(&0x0000_0400u32.to_le_bytes());
                return Ok(());
            }
            (0xe000_ed88, 4) => {
                dst.copy_from_slice(&self.cpacr.to_le_bytes());
                return Ok(());
            }
            (0xe000_ed24, 4) => {
                dst.copy_from_slice(&self.shcsr.to_le_bytes());
                return Ok(());
            }
            _ => {}
        }
        match dst.len() {
            1 => dst[0] = self.soc.read8(addr)?,
            2 => dst.copy_from_slice(&self.soc.read16(addr)?.to_le_bytes()),
            4 => dst.copy_from_slice(&self.soc.read32(addr)?.to_le_bytes()),
            8 => dst.copy_from_slice(&self.soc.read64(addr)?.to_le_bytes()),
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    fn mmio_write(&mut self, addr: u32, src: &[u8]) -> Result<(), RegisterError> {
        match (addr, src.len()) {
            (0xe000_ed88, 4) => {
                self.cpacr = u32::from_le_bytes(src.try_into().unwrap());
                return Ok(());
            }
            (0xe000_ed24, 4) => {
                self.shcsr = u32::from_le_bytes(src.try_into().unwrap());
                return Ok(());
            }
            (0xe000_ef5c..=0xe000_ef74, 4) => {
                let v = u32::from_le_bytes(src.try_into().unwrap());
                self.soc.write32(addr, v)?;
                self.cache.maintain(addr, v, &mut self.ram)?;
                return Ok(());
            }
            _ => {}
        }
        match src.len() {
            1 => self.soc.write8(addr, src[0])?,
            2 => self
                .soc
                .write16(addr, u16::from_le_bytes(src.try_into().unwrap()))?,
            4 => self
                .soc
                .write32(addr, u32::from_le_bytes(src.try_into().unwrap()))?,
            8 => self
                .soc
                .write64(addr, u64::from_le_bytes(src.try_into().unwrap()))?,
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }
}

impl Bus for SimBoard {
    fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), Fault> {
        let len = dst.len();
        if let Some(off) = addr.checked_sub(ITCM_BASE)
            && let Some(src) = self.itcm.get(off as usize..off as usize + len)
        {
            dst.copy_from_slice(src);
            return Ok(());
        }
        if let Some(off) = addr.checked_sub(FLASH_BASE)
            && let Some(src) = self.flash.get(off as usize..off as usize + len)
        {
            dst.copy_from_slice(src);
            return Ok(());
        }
        if let Some(off) = addr.checked_sub(DTCM_BASE)
            && let Some(src) = self.ram.dtcm.get(off as usize..off as usize + len)
        {
            dst.copy_from_slice(src);
            return Ok(());
        }
        if Self::cacheable_ram(addr, len) {
            let dcache_on = self.soc.system.scb.dcache_enabled();
            if self
                .cache
                .cpu_read(addr, dst, &self.soc.system.mpu, dcache_on, &mut self.ram)
            {
                return Ok(());
            }
            return Err(Fault::Read(addr));
        }
        self.mmio_read(addr, dst).map_err(|e| {
            eprintln!("sim MMIO read error at {addr:#x} (len {len}): {e}");
            Fault::Read(addr)
        })
    }

    fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), Fault> {
        let len = src.len();
        if let Some(off) = addr.checked_sub(ITCM_BASE)
            && let Some(dst) = self.itcm.get_mut(off as usize..off as usize + len)
        {
            dst.copy_from_slice(src);
            return Ok(());
        }
        if let Some(off) = addr.checked_sub(DTCM_BASE)
            && let Some(dst) = self.ram.dtcm.get_mut(off as usize..off as usize + len)
        {
            dst.copy_from_slice(src);
            return Ok(());
        }
        if Self::cacheable_ram(addr, len) {
            let dcache_on = self.soc.system.scb.dcache_enabled();
            if self
                .cache
                .cpu_write(addr, src, &self.soc.system.mpu, dcache_on, &mut self.ram)
            {
                return Ok(());
            }
            return Err(Fault::Write(addr));
        }
        self.mmio_write(addr, src).map_err(|e| {
            eprintln!("sim MMIO write error at {addr:#x} <- {src:02x?}: {e}");
            Fault::Write(addr)
        })
    }
}

pub struct SimRunner {
    cpu: Cpu,
    board: SimBoard,
}

impl SimRunner {
    pub fn boot(flash: Vec<u8>) -> Result<Self, String> {
        let sp = u32::from_le_bytes(flash[0..4].try_into().unwrap());
        let entry = u32::from_le_bytes(flash[4..8].try_into().unwrap());
        let mut cpu = Cpu::new(entry).map_err(|e| format!("Cpu::new: {e:?}"))?;
        cpu.set_sp(sp).map_err(|e| format!("set_sp: {e:?}"))?;
        // STM32H723 implements 4 NVIC/BASEPRI priority bits (0xf0).
        cpu.set_priority_bits(4);
        let mut runner = Self {
            cpu,
            board: SimBoard::new(flash),
        };
        for _ in 0..500_000 {
            runner.step_once()?;
            if runner.read_dtcm_u32(MAILBOX) == MAGIC {
                let hdr = runner.read_header();
                if hdr.build_id != BUILD_ID {
                    return Err(format!("unexpected build_id {:#x}", hdr.build_id));
                }
                return Ok(runner);
            }
        }
        Err(format!(
            "sim did not publish HWD1 magic (pc={:#x})",
            runner.cpu.pc()
        ))
    }

    fn read_dtcm_u32(&self, addr: u32) -> u32 {
        let off = (addr - DTCM_BASE) as usize;
        u32::from_le_bytes(self.board.ram.dtcm[off..off + 4].try_into().unwrap())
    }

    fn write_dtcm_u32(&mut self, addr: u32, val: u32) {
        let off = (addr - DTCM_BASE) as usize;
        self.board.ram.dtcm[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }

    pub fn read_header(&self) -> MailboxHeader {
        let words = bytes_to_words(&self.board.ram.dtcm[0..48]);
        MailboxHeader::from_words(&words)
    }

    fn step_once(&mut self) -> Result<(), String> {
        // Deliver highest-priority unmasked pending exception before stepping.
        self.board.soc.refresh_interrupts();
        if let Some(exc) = self.board.soc.select_masked(
            self.cpu.interrupts_masked(),
            self.cpu.faultmask(),
            self.cpu.basepri(),
        ) {
            let vec_off = 4 * usize::from(exc.number());
            let handler =
                u32::from_le_bytes(self.board.flash[vec_off..vec_off + 4].try_into().unwrap());
            let entered = match exc {
                Exception::External(irq) => self
                    .cpu
                    .preempt_irq(irq, handler, &mut self.board)
                    .map_err(|e| format!("preempt_irq({irq}): {e:?}"))?,
                Exception::PendSv => self
                    .cpu
                    .preempt_system_exception(
                        keel_thumb_interp::SystemException::PendSv,
                        handler,
                        &mut self.board,
                    )
                    .map_err(|e| format!("preempt PendSv: {e:?}"))?,
                Exception::SysTick => self
                    .cpu
                    .preempt_system_exception(
                        keel_thumb_interp::SystemException::SysTick,
                        handler,
                        &mut self.board,
                    )
                    .map_err(|e| format!("preempt SysTick: {e:?}"))?,
            };
            if entered {
                self.board
                    .soc
                    .nvic
                    .accept_masked(
                        exc,
                        self.cpu.interrupts_masked(),
                        self.cpu.faultmask(),
                        self.cpu.basepri(),
                    )
                    .map_err(|e| format!("nvic.enter_masked({exc:?}): {e}"))?;
            }
        }

        let prev_ipsr = self.cpu.ipsr();
        let pc = self.cpu.pc();
        let code = self
            .board
            .fetch_slice(pc)
            .ok_or_else(|| format!("sim fetch out of bounds at {pc:#x}"))?
            .to_vec();
        let stop = self
            .cpu
            .step_with_bus(&code, &mut self.board)
            .map_err(|e| format!("sim fault at pc={pc:#x}: {e:?}"))?;
        if let Some(bkpt) = stop {
            return Err(format!("sim hit unexpected bkpt #{bkpt} at pc={pc:#x}"));
        }
        if prev_ipsr != 0 && self.cpu.ipsr() != prev_ipsr {
            let completed = match prev_ipsr {
                14 => Exception::PendSv,
                15 => Exception::SysTick,
                n if n >= 16 => Exception::External(n - 16),
                _ => return Err(format!("unexpected completed ipsr {prev_ipsr}")),
            };
            self.board
                .soc
                .nvic
                .complete(completed)
                .map_err(|e| format!("nvic.complete({completed:?}): {e}"))?;
        }
        Ok(())
    }

    pub fn exec_command(
        &mut self,
        cmd: u32,
        arg0: u32,
        payload_in: &[u8],
        out_elem_bytes: usize,
    ) -> Result<(MailboxHeader, Vec<u8>), String> {
        let pay_off = (PAYLOAD - DTCM_BASE) as usize;
        if !payload_in.is_empty() {
            self.board.ram.dtcm[pay_off..pay_off + payload_in.len()].copy_from_slice(payload_in);
        }
        let before_seq = self.read_dtcm_u32(MAILBOX + 0x10);
        self.write_dtcm_u32(MAILBOX + 8, arg0);
        self.write_dtcm_u32(MAILBOX + 4, cmd);

        for steps in 1..=20_000_000u64 {
            self.step_once()?;
            // Pump DMA (bypassing D-cache!) and advance peripherals periodically.
            if steps & 31 == 0 {
                let _ = self.board.soc.pump_dma(&mut self.board.ram);
                self.board.soc.advance_us(1);
            }
            if self.read_dtcm_u32(MAILBOX + 4) == 0
                && self.read_dtcm_u32(MAILBOX + 0x10) != before_seq
            {
                let hdr = self.read_header();
                if hdr.status != 0 {
                    return Err(format!(
                        "sim command {cmd} returned status {:#x}",
                        hdr.status
                    ));
                }
                let out_len = hdr.out_count as usize * out_elem_bytes;
                let out = self.board.ram.dtcm[pay_off..pay_off + out_len].to_vec();
                if out_len > 0 {
                    let got = crc32(&out);
                    if got != hdr.out_crc32 {
                        return Err(format!(
                            "sim CRC mismatch: hdr={:#010x}, got={got:#010x}",
                            hdr.out_crc32
                        ));
                    }
                }
                return Ok((hdr, out));
            }
        }
        Err(format!(
            "sim command {cmd} (arg0={arg0:#x}) exceeded 20M instruction limit at pc={:#x}",
            self.cpu.pc()
        ))
    }
}
