//! Keel + Plimsoll reference simulator running the exact same `guest.bin` image.

use keel_thumb_interp::{Bus, Cpu, Fault};
use plimsoll::stm32h723::{
    CanLevel, DataCache, DmaMemory, Exception, RegisterError, Stm32h723,
    extra::{Adc3, Bdma, Wwdg1},
};

use crate::protocol::{
    BUILD_ID, CMD_ISA_BATCH, CMD_PERIPH_SUITE, ISA_CASE_SIZE, IsaCase, MAGIC, MAILBOX,
    MailboxHeader, PAYLOAD, SUITE_CAN_WIRE, bytes_to_words, crc32,
};

const ITCM_BASE: u32 = 0x0000_0000;
const ITCM_LEN: usize = 0x1_0000;
const FLASH_BASE: u32 = 0x0800_0000;
const DTCM_BASE: u32 = 0x2000_0000;
const DTCM_LEN: usize = 0x2_0000;
const AXI_BASE: u32 = 0x2400_0000;
const AXI_LEN: usize = 0x2_0000;
const SRAM1_BASE: u32 = 0x3000_0000;
const SRAM1_LEN: usize = 0x4000;
const SRAM4_BASE: u32 = 0x3800_0000;
const SRAM4_LEN: usize = 0x4000;

struct BackingRam {
    axi: Vec<u8>,
    sram1: Vec<u8>,
    sram4: [u8; SRAM4_LEN],
    dtcm: Vec<u8>,
}

impl BackingRam {
    fn new() -> Self {
        Self {
            axi: vec![0; AXI_LEN],
            sram1: vec![0; SRAM1_LEN],
            sram4: [0; SRAM4_LEN],
            dtcm: vec![0; DTCM_LEN],
        }
    }

    fn slice(&self, addr: u32, len: usize) -> Option<&[u8]> {
        for (base, mem) in [
            (AXI_BASE, self.axi.as_slice()),
            (SRAM1_BASE, self.sram1.as_slice()),
            (SRAM4_BASE, self.sram4.as_slice()),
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
            (SRAM4_BASE, self.sram4.as_mut_slice()),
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
    bdma: Bdma,
    adc3: Adc3,
    wwdg1: Wwdg1,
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
            bdma: Bdma::default(),
            adc3: Adc3::default(),
            wwdg1: Wwdg1::default(),
            cpacr: 0,
            shcsr: 0,
        }
    }

    fn fetch_four(&self, pc: u32) -> Option<([u8; 4], usize)> {
        let slice = if let Some(off) = pc.checked_sub(FLASH_BASE) {
            self.flash.get(off as usize..)?
        } else {
            let off = pc.checked_sub(ITCM_BASE)?;
            self.itcm.get(off as usize..)?
        };
        let n = slice.len().min(4);
        if n < 2 {
            return None;
        }
        let mut out = [0u8; 4];
        out[..n].copy_from_slice(&slice[..n]);
        Some((out, n))
    }

    fn cacheable_ram(addr: u32, len: usize) -> bool {
        let end = addr.wrapping_add(len as u32);
        (addr >= AXI_BASE && end <= AXI_BASE + AXI_LEN as u32)
            || (addr >= SRAM1_BASE && end <= SRAM1_BASE + SRAM1_LEN as u32)
            || (addr >= SRAM4_BASE && end <= SRAM4_BASE + SRAM4_LEN as u32)
    }

    fn pump_bdma(&mut self) {
        for ch in 0..8u8 {
            while self.bdma.memory_to_memory(ch, &mut self.ram.sram4).is_ok() {}
        }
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
            (0x5802_5400..=0x5802_581c, 4) => {
                let v = self.bdma.read32(addr)?;
                dst.copy_from_slice(&v.to_le_bytes());
                return Ok(());
            }
            (0x5802_6000..=0x5802_63ff, 4) => {
                let v = self.adc3.read32(addr - 0x5802_6000)?;
                dst.copy_from_slice(&v.to_le_bytes());
                return Ok(());
            }
            (0x5000_3000..=0x5000_300c, 4) => {
                let v = self.wwdg1.read32(addr - 0x5000_3000)?;
                dst.copy_from_slice(&v.to_le_bytes());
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
            (0x5802_4488, 4) => {
                // RCC_AHB4RSTR: mirror BDMA (bit 21) and ADC3 (bit 24) resets to extra models.
                let v = u32::from_le_bytes(src.try_into().unwrap());
                if v & (1 << 21) != 0 {
                    self.bdma = Bdma::default();
                }
                if v & (1 << 24) != 0 {
                    self.adc3 = Adc3::default();
                }
            }
            (0x5802_5400..=0x5802_581c, 4) => {
                let v = u32::from_le_bytes(src.try_into().unwrap());
                self.bdma.write32(addr, v)?;
                self.pump_bdma();
                return Ok(());
            }
            (0x5802_6000..=0x5802_63ff, 4) => {
                let v = u32::from_le_bytes(src.try_into().unwrap());
                self.adc3.write32(addr - 0x5802_6000, v)?;
                return Ok(());
            }
            (0x5000_3000..=0x5000_300c, 4) => {
                let v = u32::from_le_bytes(src.try_into().unwrap());
                self.wwdg1.write32(addr - 0x5000_3000, v)?;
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
        let (code, code_len) = self
            .board
            .fetch_four(pc)
            .ok_or_else(|| format!("sim fetch out of bounds at {pc:#x}"))?;
        let stop = self
            .cpu
            .step_with_bus(&code[..code_len], &mut self.board)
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

    /// High-throughput ISA batch runner skipping per-instruction NVIC/DMA/CRC overhead.
    pub fn exec_isa_batch_fast(&mut self, cases: &[IsaCase]) -> Result<Vec<IsaCase>, String> {
        let pay_off = (PAYLOAD - DTCM_BASE) as usize;
        for (i, c) in cases.iter().enumerate() {
            let off = pay_off + i * ISA_CASE_SIZE;
            self.board.ram.dtcm[off..off + ISA_CASE_SIZE].copy_from_slice(&c.to_bytes());
        }
        let before_seq = self.read_dtcm_u32(MAILBOX + 0x10);
        self.write_dtcm_u32(MAILBOX + 8, cases.len() as u32);
        self.write_dtcm_u32(MAILBOX + 12, 1); // skip guest CRC32
        self.write_dtcm_u32(MAILBOX + 4, CMD_ISA_BATCH);

        for _ in 1..=20_000_000u64 {
            let pc = self.cpu.pc();
            let (code, code_len) = self
                .board
                .fetch_four(pc)
                .ok_or_else(|| format!("sim fetch out of bounds at {pc:#x}"))?;
            let stop = self
                .cpu
                .step_with_bus(&code[..code_len], &mut self.board)
                .map_err(|e| {
                    format!(
                        "sim fault at pc={pc:#x} bytes={:02x?}: {e:?}",
                        &code[..code_len]
                    )
                })?;
            if let Some(bkpt) = stop {
                return Err(format!("sim hit unexpected bkpt #{bkpt} at pc={pc:#x}"));
            }
            if self.read_dtcm_u32(MAILBOX + 4) == 0
                && self.read_dtcm_u32(MAILBOX + 0x10) != before_seq
            {
                let out_len = cases.len() * ISA_CASE_SIZE;
                let out = &self.board.ram.dtcm[pay_off..pay_off + out_len];
                return Ok(out
                    .as_chunks::<ISA_CASE_SIZE>()
                    .0
                    .iter()
                    .map(|c| IsaCase::from_bytes(c))
                    .collect());
            }
        }
        Err(format!(
            "sim fast ISA batch exceeded 20M instruction limit at pc={:#x}",
            self.cpu.pc()
        ))
    }

    fn pump_can_wire(&mut self) {
        let fdcan = &mut self.board.soc.fdcan;
        // Advance Bus-Off recovery bits for any controller that left INIT while Bus-Off.
        for bus in [1u8, 2u8] {
            let base = if bus == 1 { 0x4000_a000 } else { 0x4000_a400 };
            let cccr = fdcan.read32(base + 0x18).unwrap_or(1);
            if fdcan.bus_off(bus).unwrap_or(false) && cccr & 1 == 0 {
                let _ = fdcan.observe_bits(bus, CanLevel::Recessive, 256);
            } else if cccr & 1 == 0 && !fdcan.active(bus).unwrap_or(false) {
                let _ = fdcan.observe_bits(bus, CanLevel::Recessive, 11);
            }
        }
        let a1 = fdcan.active(1).unwrap_or(false);
        let a2 = fdcan.active(2).unwrap_or(false);
        let has1 = a1 && fdcan.read32(0x4000_a0cc).unwrap_or(0) != 0;
        let has2 = a2 && fdcan.read32(0x4000_a4cc).unwrap_or(0) != 0;

        // Both active: check whether nominal bitrates match.
        if a1 && a2 {
            let nbtp1 = fdcan.read32(0x4000_a01c).unwrap_or(0);
            let nbtp2 = fdcan.read32(0x4000_a41c).unwrap_or(0);
            if nbtp1 != nbtp2 {
                // Mismatched bitrates: peer drives active error frames -> real Bus-Off!
                if has1 {
                    let _ = fdcan.tx_bit_error(1);
                }
                if has2 {
                    let _ = fdcan.tx_bit_error(2);
                }
                return;
            }
            // Arbitrate between FDCAN1 and FDCAN2 by standard/extended CAN ID priority.
            let winner = match (has1, has2) {
                (true, true) => match (
                    fdcan.pending(1).ok().flatten(),
                    fdcan.pending(2).ok().flatten(),
                ) {
                    (Some(f1), Some(f2)) if f2.id < f1.id => Some(2u8),
                    _ => Some(1u8),
                },
                (true, false) => Some(1u8),
                (false, true) => Some(2u8),
                (false, false) => None,
            };
            if let Some(tx_bus) = winner {
                let rx_bus = if tx_bus == 1 { 2 } else { 1 };
                if let Ok(Some(frame)) = fdcan.arbitrate_wire(tx_bus, None) {
                    let _ = fdcan.receive_wire(rx_bus, &frame);
                }
            }
        } else if has1 {
            // FDCAN2 silent/INIT -> missing ACK climbs TEC to 128 (Error-Passive).
            let _ = fdcan.tx_ack_error(1);
        } else if has2 {
            let _ = fdcan.tx_ack_error(2);
        }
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
        self.write_dtcm_u32(MAILBOX + 12, 0);
        self.write_dtcm_u32(MAILBOX + 4, cmd);
        let can_wire = cmd == CMD_PERIPH_SUITE && (arg0 & SUITE_CAN_WIRE != 0);

        for steps in 1..=20_000_000u64 {
            self.step_once()?;
            // Pump DMA (bypassing D-cache!) and advance peripherals periodically.
            if steps & 31 == 0 {
                let _ = self.board.soc.pump_dma(&mut self.board.ram);
                self.board.soc.advance_us(1);
                let _ = self.board.wwdg1.advance_pclk_cycles(64);
                if can_wire {
                    self.pump_can_wire();
                }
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
