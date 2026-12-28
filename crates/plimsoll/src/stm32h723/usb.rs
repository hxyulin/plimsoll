//! STM32H723 RM0468 Rev 3 §§62.14 and 62.15.6. ES0491 Rev 9 §2.23.1 is host-only.

use super::RegisterError;
use RegisterError::{Access, Configuration, State};
use std::collections::VecDeque;

const ENDPOINTS: usize = 9;
// RM0468 Rev 3 §§62.2 and 62.11.1 describe eight non-control IN endpoints and dedicated
// transmit FIFOs. The full DWC2 GHWCFG4 word is from the STM32H730 OTG_HS core capture:
// https://github.com/hathach/tinyusb/issues/1655
const GHWCFG4: u32 = 0xe3f0_0030;
const RXFLVL: u32 = 1 << 4;
const GOUTNAKEFF: u32 = 1 << 7;
const USBSUSP: u32 = 1 << 11;
const WKUPINT: u32 = 1 << 31;
const USBRST: u32 = 1 << 12;
const ENUMDNE: u32 = 1 << 13;
const IEPINT: u32 = 1 << 18;
const OEPINT: u32 = 1 << 19;
const SGONAK: u32 = 1 << 9;
const CGONAK: u32 = 1 << 10;

const ACTIVE: u32 = 1 << 15;
const DATA1: u32 = 1 << 16;
const NAK: u32 = 1 << 17;
const STALL: u32 = 1 << 21;
const CNAK: u32 = 1 << 26;
const SNAK: u32 = 1 << 27;
const DISABLE: u32 = 1 << 30;
const ENABLE: u32 = 1 << 31;
const XFRC: u32 = 1;
const EPDISD: u32 = 1 << 1;
const STUP: u32 = 1 << 3;
const INEPNE: u32 = 1 << 6;
const TXFE: u32 = 1 << 7;
const PACKET: u32 = 1 << 19;
const PKTCNT_MASK: u32 = 0x3ff << 19;
const SIZE: u32 = PACKET - 1;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Endpoint {
    ctl: u32,
    int: u32,
    size: u32,
    disable_pending: bool,
}

impl Endpoint {
    fn control(
        &mut self,
        n: usize,
        input: bool,
        value: u32,
        manual_epdis: bool,
    ) -> Result<(), RegisterError> {
        let writable = if n == 0 {
            ACTIVE | STALL | 3
        } else {
            ACTIVE | STALL | (3 << 18) | 0x7ff | if input { 15 << 22 } else { 0 }
        };
        let pid = if n == 0 {
            0
        } else if input {
            1 << 28
        } else {
            3 << 28
        };
        let allowed =
            writable | pid | NAK | CNAK | SNAK | DISABLE | ENABLE | if n == 0 { 0 } else { DATA1 };
        if value & !allowed != 0
            || value & (CNAK | SNAK) == CNAK | SNAK
            || value & (3 << 28) == 3 << 28
            || (value >> 22) & 15 >= ENDPOINTS as u32
        {
            return Err(Configuration);
        }
        if self.ctl & ENABLE != 0 && (self.ctl ^ value) & (writable & !STALL) != 0 {
            return Err(State);
        }
        if value & DISABLE != 0 && self.ctl & ENABLE == 0 {
            return Err(State);
        }
        let state = self.ctl & (ENABLE | DATA1 | NAK);
        let mut ctl = state | (value & (ENABLE | writable));
        if n == 0 {
            ctl |= ACTIVE;
        }
        if n == 0 && !input {
            ctl |= self.ctl & STALL;
        }
        if n != 0 && ctl & ACTIVE != 0 {
            let mps = ctl & 0x7ff;
            let kind = ctl >> 18 & 3;
            if !(1..=64).contains(&mps) || kind < 2 || kind == 2 && !matches!(mps, 8 | 16 | 32 | 64)
            {
                return Err(Configuration);
            }
        }
        if value & (1 << 28) != 0 {
            ctl &= !DATA1;
        }
        if value & (1 << 29) != 0 {
            ctl |= DATA1;
        }
        if value & CNAK != 0 {
            ctl &= !NAK;
        }
        let mut int = self.int;
        if value & SNAK != 0 {
            ctl |= NAK;
            if input {
                int |= INEPNE;
            }
        }
        if value & DISABLE != 0 {
            if manual_epdis || self.disable_pending {
                self.disable_pending = true;
            } else {
                ctl &= !ENABLE;
                int |= EPDISD;
            }
        } else if ctl & ENABLE != 0 {
            if ctl & ACTIVE == 0 {
                return Err(State);
            }
            let max = if n == 0 { 64 >> (ctl & 3) } else { ctl & 0x7ff };
            let pktcnt = (self.size & PKTCNT_MASK) >> 19;
            if n == 0 {
                if self.size & SIZE > max {
                    return Err(Configuration);
                }
                if pktcnt == 0 && input {
                    return Err(Configuration);
                }
            } else if pktcnt == 0 || self.size & SIZE > pktcnt * max {
                return Err(Configuration);
            }
        }
        self.ctl = ctl;
        self.int = int;
        Ok(())
    }

    fn program_size(&mut self, n: usize, input: bool, value: u32) -> Result<(), RegisterError> {
        if n == 0 {
            let setup = if !input { 3 << 29 } else { 0 };
            if value & !(setup | PACKET | 0x7f) != 0 || value & SIZE > 64 {
                return Err(Configuration);
            }
        } else if value & !(PKTCNT_MASK | SIZE) != 0 {
            return Err(Configuration);
        }
        if self.ctl & ENABLE != 0 {
            return Err(State);
        }
        self.size = value;
        Ok(())
    }

    fn ready(&self) -> bool {
        self.ctl & (ACTIVE | STALL | NAK) == ACTIVE
    }

    fn max_packet(&self, n: usize) -> usize {
        if n == 0 {
            64 >> (self.ctl & 3)
        } else {
            (self.ctl & 0x7ff) as usize
        }
    }
}

/// OTG_HS in full-speed programmed-I/O device mode, with multi-packet Bulk/Interrupt transfers.
///
/// Use peripheral-relative offsets. Host events include the handshake. Core reset and
/// FIFO flushes complete synchronously. No DMA, host mode, isochronous traffic or PHY timing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsbOtgHs {
    gotgctl: u32,
    gahbcfg: u32,
    gusbcfg: u32,
    events: u32,
    gintmsk: u32,
    gccfg: u32,
    cid: u32,
    dcfg: u32,
    dctl: u32,
    global_out_nak: bool,
    dsts: u32,
    diepmsk: u32,
    doepmsk: u32,
    daintmsk: u32,
    diepempmsk: u32,
    pcgcctl: u32,
    input: [Endpoint; ENDPOINTS],
    output: [Endpoint; ENDPOINTS],
    tx_size: [u32; ENDPOINTS],
    tx: [Vec<u8>; ENDPOINTS],
    rx_depth: u32,
    rx: VecDeque<u32>,
    payload_words: u32,
    frame_us: Option<u32>,
    send_sof: bool,
    manual_epdis: bool,
}

impl Default for UsbOtgHs {
    fn default() -> Self {
        let mut output: [Endpoint; ENDPOINTS] = Default::default();
        output[0].ctl = ACTIVE;
        Self {
            gotgctl: 0x0001_0000,
            gahbcfg: 0,
            gusbcfg: 0x1400,
            events: 0,
            gintmsk: 0,
            gccfg: 0,
            cid: 0x2300,
            dcfg: 0x0220_0000,
            dctl: 2,
            global_out_nak: false,
            dsts: 0x10,
            diepmsk: 0,
            doepmsk: 0,
            daintmsk: 0,
            diepempmsk: 0,
            pcgcctl: 0x200b_8000,
            input: Default::default(),
            output,
            tx_size: std::array::from_fn(|n| 0x0200_0200 + n as u32 * 0x200),
            tx: Default::default(),
            rx_depth: 1024,
            rx: VecDeque::new(),
            payload_words: 0,
            frame_us: None,
            send_sof: true,
            manual_epdis: false,
        }
    }
}

impl UsbOtgHs {
    /// Delay completion of future IN endpoint disable commands (RM0468 Rev 3 §§62.14.54–55).
    pub fn set_manual_epdis(&mut self, manual: bool) {
        self.manual_epdis = manual;
    }

    /// Complete a pending IN endpoint disable and latch DIEPINT.EPDISD.
    ///
    /// # Errors
    /// Rejects absent endpoints and endpoints without a pending disable.
    pub fn complete_epdis(&mut self, ep: u8) -> Result<(), RegisterError> {
        let ep = self.input.get_mut(usize::from(ep)).ok_or(Access)?;
        if !ep.disable_pending {
            return Err(State);
        }
        ep.disable_pending = false;
        ep.ctl &= !ENABLE;
        ep.int |= EPDISD;
        Ok(())
    }

    /// Read DCFG.DAD, in the range 0 through 127.
    pub fn device_address(&self) -> u8 {
        ((self.dcfg >> 4) & 127) as u8
    }

    /// Read DCTL.SDIS.
    pub fn soft_disconnected(&self) -> bool {
        self.dctl & 2 != 0
    }

    fn connected(&self) -> bool {
        !self.soft_disconnected()
            && self.gusbcfg & 0x4000_0040 == 0x4000_0040
            && self.gccfg & (1 << 16) != 0
            && self.dcfg & 3 == 3
            && self.pcgcctl & 3 == 0
            && if self.gotgctl & 64 != 0 {
                self.gotgctl & 128 != 0
            } else {
                self.gccfg & (1 << 21) != 0
            }
    }

    fn online(&self) -> bool {
        self.connected() && self.frame_us.is_some() && self.send_sof
    }

    /// Supply a bus reset through full-speed enumeration. Both events latch until acknowledged.
    ///
    /// # Errors
    /// Requires a connected, powered internal full-speed PHY and a valid B-session.
    pub fn bus_reset(&mut self) -> Result<(), RegisterError> {
        if !self.connected() {
            return Err(State);
        }
        self.frame_us = Some(0);
        self.send_sof = true;
        self.dcfg &= !(127 << 4);
        self.global_out_nak = false;
        self.dsts = 3 << 1;
        self.rx.clear();
        self.payload_words = 0;
        for fifo in &mut self.tx {
            fifo.clear();
        }
        for ep in self.input.iter_mut().chain(&mut self.output) {
            *ep = Endpoint {
                ctl: NAK,
                ..Endpoint::default()
            };
        }
        self.input[0].ctl |= ACTIVE;
        self.output[0].ctl |= ACTIVE;
        self.events = USBRST | ENUMDNE;
        Ok(())
    }

    /// Advance explicit host time. A frame lasts 1 ms and 3 ms of silence causes suspend.
    pub fn advance_us(&mut self, elapsed_us: u32) {
        if !self.connected() || self.dsts & 1 != 0 {
            return;
        }
        let Some(us) = &mut self.frame_us else { return };
        let time = u64::from(*us) + u64::from(elapsed_us);
        if self.send_sof {
            *us = (time % 1000) as u32;
            if time >= 1000 {
                let frame = ((self.dsts >> 8) + (time / 1000) as u32) & 0x7ff;
                self.dsts = (self.dsts & !0x003f_ff00) | (frame << 8);
                self.events |= 8;
            }
        } else if time >= 3000 {
            self.dsts |= 1;
            self.events |= USBSUSP;
        } else {
            *us = time as u32;
        }
    }

    /// Stop or resume periodic host frames. Resuming from suspend latches WKUPINT.
    ///
    /// # Errors
    /// Requires a live host session.
    pub fn set_sof(&mut self, enabled: bool) -> Result<(), RegisterError> {
        if !self.connected() || self.frame_us.is_none() {
            return Err(State);
        }
        if self.send_sof != enabled {
            self.frame_us = Some(0);
        }
        self.send_sof = enabled;
        if enabled && self.dsts & 1 != 0 {
            self.dsts &= !1;
            self.events |= WKUPINT;
        }
        Ok(())
    }

    fn fifo(&self, n: usize) -> usize {
        if self.input[n].ctl & ACTIVE == 0 {
            n
        } else {
            ((self.input[n].ctl >> 22) & 15) as usize
        }
    }

    fn daint(&self) -> u32 {
        let mut bits = 0;
        for n in 0..ENDPOINTS {
            if self.input[n].int & self.diepmsk != 0
                || self.diepempmsk & (1 << n) != 0 && self.tx_empty(n)
            {
                bits |= 1 << n;
            }
            if self.output[n].int & self.doepmsk != 0 {
                bits |= 1 << (16 + n);
            }
        }
        bits
    }

    fn gintsts(&self) -> u32 {
        let mut status = self.events | 0x0400_0020;
        if self.global_out_nak {
            status |= GOUTNAKEFF;
        }
        if !self.rx.is_empty() {
            status |= RXFLVL;
        }
        if self.daintmsk != 0 {
            let endpoints = self.daint() & self.daintmsk;
            if endpoints & 0xffff != 0 {
                status |= IEPINT;
            }
            if endpoints >> 16 != 0 {
                status |= OEPINT;
            }
        }
        status
    }

    /// Test the masked global interrupt output, including GAHBCFG.GINT.
    pub fn irq_asserted(&self) -> bool {
        self.gahbcfg & 1 != 0 && self.gintsts() & self.gintmsk != 0
    }

    fn pop_status(&mut self) -> Option<u32> {
        if self.payload_words != 0 {
            return None;
        }
        let status = self.rx.pop_front().unwrap_or(0);
        self.payload_words = ((status >> 4) & 0x7ff).div_ceil(4);
        let ep = &mut self.output[(status & 15) as usize];
        match status >> 17 & 15 {
            3 => ep.int |= XFRC,
            4 => ep.int |= STUP,
            _ => return Some(status),
        }
        ep.ctl &= !ENABLE;
        Some(status)
    }

    // RM0468 §§62.14.3, 62.14.55. TXFE is a level, independent of W1C.
    fn tx_empty(&self, n: usize) -> bool {
        let fifo = self.fifo(n);
        if self.gahbcfg & 128 == 0 {
            self.free_words(n) * 2 >= self.tx_size[fifo] >> 16
        } else {
            self.tx[fifo].is_empty()
        }
    }

    fn free_words(&self, n: usize) -> u32 {
        (self.tx_size[self.fifo(n)] >> 16).saturating_sub(self.tx[self.fifo(n)].len() as u32 / 4)
    }

    /// Read a word. GRXSTSP pops status. FIFO 0 drains the corresponding payload.
    ///
    /// # Errors
    /// Rejects unsupported addresses, empty payload reads and status reads mid-payload.
    pub fn read32(&mut self, offset: u32) -> Result<u32, RegisterError> {
        let endpoint = |base: u32| ((offset - base) / 32) as usize;
        Ok(match offset {
            0 => self.gotgctl,
            4 => 0,
            0x08 => self.gahbcfg,
            0x0c => self.gusbcfg,
            0x10 => 1 << 31, // AHB idle, flushes and core reset finish synchronously.
            0x14 => self.gintsts(),
            0x18 => self.gintmsk,
            0x1c if self.payload_words == 0 => self.rx.front().copied().unwrap_or(0),
            0x1c => return Err(State),
            0x20 => self.pop_status().ok_or(State)?,
            0x24 => self.rx_depth,
            0x28 => self.tx_size[0],
            0x38 => self.gccfg, // GGPIO on the OTG core
            0x3c => self.cid,
            0x50 => GHWCFG4,
            0x104..=0x120 if offset.is_multiple_of(4) => {
                self.tx_size[((offset - 0x100) / 4) as usize]
            }
            0x800 => self.dcfg,
            0x804 => self.dctl,
            0x808 => self.dsts,
            0x810 => self.diepmsk,
            0x814 => self.doepmsk,
            0x818 => self.daint(),
            0x81c => self.daintmsk,
            0x834 => self.diepempmsk,
            0x900..=0xa18 => {
                let n = endpoint(0x900);
                match offset & 31 {
                    0 => self.input[n].ctl,
                    8 => self.input[n].int | if self.tx_empty(n) { TXFE } else { 0 },
                    0x10 => self.input[n].size,
                    0x18 => self.free_words(n),
                    _ => return Err(Access),
                }
            }
            0xb00..=0xc10 => {
                let n = endpoint(0xb00);
                match offset & 31 {
                    0 => self.output[n].ctl,
                    8 => self.output[n].int | 0x80, // Reserved bit reads high (§62.14.61).
                    0x10 => self.output[n].size,
                    _ => return Err(Access),
                }
            }
            0xe00 => self.pcgcctl,
            0x1000 => {
                if self.payload_words == 0 {
                    return Err(State);
                }
                let word = self.rx.pop_front().ok_or(State)?;
                self.payload_words -= 1;
                word
            }
            _ => return Err(Access),
        })
    }

    fn reset_control(&mut self, value: u32) -> Result<(), RegisterError> {
        // RM0468 §§62.14.5, 62.15.6: flushing a TX FIFO while a bound IN endpoint is still
        // enabled (`EPENA=1`) without first setting `SNAK` -> `INEPNE` -> `EPDIS` wedges the
        // endpoint on silicon. Reject atomically before clearing any FIFO.
        if value & 0x20 != 0 && value & 1 == 0 {
            let fifo = (value >> 6) & 31;
            let active_in =
                self.input.iter().enumerate().any(|(n, ep)| {
                    ep.ctl & ENABLE != 0 && (fifo == 16 || self.fifo(n) as u32 == fifo)
                });
            if active_in {
                return Err(State);
            }
        }
        if value & 1 != 0 {
            // CSRST preserves the PHY, disconnect and clock selections (§62.14.5).
            *self = Self {
                gccfg: self.gccfg,
                pcgcctl: 0x200b_8000 | (self.pcgcctl & 3),
                dcfg: 0x0220_0000 | (self.dcfg & 3),
                dctl: self.dctl & 2,
                manual_epdis: self.manual_epdis,
                ..Self::default()
            };
        }
        if value & 0x10 != 0 {
            self.rx.clear();
            self.payload_words = 0;
        }
        if value & 0x20 != 0 {
            let fifo = (value >> 6) & 31;
            for (n, tx) in self.tx.iter_mut().enumerate() {
                if fifo == 16 || fifo == n as u32 {
                    tx.clear();
                }
            }
        }
        Ok(())
    }

    /// Write a word, including interrupt acknowledgments and little-endian FIFO data.
    ///
    /// # Errors
    /// Rejects unknown addresses, reserved bits, unsupported modes, full FIFOs and
    /// invalid endpoint state before applying the write.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        let endpoint = |base: u32| ((offset - base) / 32) as usize;
        match offset {
            0 if value & !0x0009_00cc == 0 => {
                self.gotgctl = 0x10000 | (value & 0xcc) | u32::from(value & 0xc0 == 0xc0) << 19;
            }
            4 if value & !0x000e_0304 == 0 => {} // No OTG negotiation events.
            8 if value & !0x81 == 0 => self.gahbcfg = value,
            12 if value & !0x4000_3c47 == 0 => self.gusbcfg = value,
            0x10 => {
                let fifo = (value >> 6) & 31;
                if value & !0x8000_07f1 != 0 || fifo > 8 && fifo != 16 {
                    return Err(Configuration);
                }
                self.reset_control(value)?;
            }
            0x14 if value & 0x0003_0300 == 0 => self.events &= !value,
            0x18 if value & 0x0003_0301 == 0 => self.gintmsk = value,
            0x24 if value <= 1024 => {
                if !self.rx.is_empty() {
                    return Err(State);
                }
                self.rx_depth = value;
            }
            0x28 | 0x104..=0x120 if offset.is_multiple_of(4) => {
                let n = if offset == 0x28 {
                    0
                } else {
                    ((offset - 0x100) / 4) as usize
                };
                let depth = value >> 16;
                if !(16..=512).contains(&depth) || (value & 0xffff) + depth > 1024 {
                    return Err(Configuration);
                }
                if !self.tx[n].is_empty() {
                    return Err(State);
                }
                self.tx_size[n] = value;
            }
            0x38 if value & !0x0021_000f == 0 => self.gccfg = value & 0x0021_0000,
            0x3c => self.cid = value,
            0x800 if value & !0x0320_1ff3 == 0 && value & 3 == 3 => {
                self.dcfg = value | 0x0020_0000;
            }
            0x804 if value & !0x0e02 == 0 && value & (SGONAK | CGONAK) != (SGONAK | CGONAK) => {
                // RM0468 §62.17.24: SGONAK (bit 9) and CGONAK (bit 10) are write-only strobes.
                self.dctl = value & 0x802;
                if value & SGONAK != 0 {
                    self.global_out_nak = true;
                } else if value & CGONAK != 0 {
                    self.global_out_nak = false;
                }
                if value & 2 != 0 {
                    self.frame_us = None;
                }
            }
            0x810 if value & !0x237f == 0 => self.diepmsk = value,
            0x814 if value & !0x737f == 0 => self.doepmsk = value,
            0x81c if value & !0x01ff_01ff == 0 => self.daintmsk = value,
            0x834 if value & !0x1ff == 0 => self.diepempmsk = value,
            0x900..=0xa10 => {
                let n = endpoint(0x900);
                match offset & 31 {
                    0 => {
                        let fifo = value >> 22 & 15;
                        if n != 0 && value & ACTIVE != 0 && fifo == 0 {
                            return Err(Configuration);
                        }
                        if value & ACTIVE != 0
                            && self.input.iter().enumerate().any(|(i, ep)| {
                                i != n && ep.ctl & ACTIVE != 0 && self.fifo(i) == fifo as usize
                            })
                        {
                            return Err(Configuration);
                        }
                        self.input[n].control(n, true, value, self.manual_epdis)?;
                        if n == 0 {
                            self.output[0].ctl = (self.output[0].ctl & !3) | (value & 3);
                        }
                    }
                    8 if value & !0x2bff == 0 => self.input[n].int &= !value,
                    8 => return Err(Configuration),
                    16 => self.input[n].program_size(n, true, value)?,
                    _ => return Err(Access),
                }
            }
            0xb00..=0xc10 => {
                let n = endpoint(0xb00);
                match offset & 31 {
                    0 if n == 0 && value & DISABLE != 0 => return Err(Configuration),
                    0 if n == 0 => self.output[0].control(
                        0,
                        false,
                        (value & !3) | (self.input[0].ctl & 3),
                        false,
                    )?,
                    0 => self.output[n].control(n, false, value, false)?,
                    8 if value & !0xf3ff == 0 => self.output[n].int &= !value,
                    8 => return Err(Configuration),
                    16 => self.output[n].program_size(n, false, value)?,
                    _ => return Err(Access),
                }
            }
            0xe00 if value & !0x200b_8003 == 0 && matches!(value & !3, 0 | 0x200b_8000) => {
                self.pcgcctl = 0x200b_8000 | value;
            }
            0x1000..=0x9000 if offset.is_multiple_of(0x1000) => {
                let n = (offset / 0x1000 - 1) as usize;
                if self.free_words(n) == 0 {
                    return Err(State);
                }
                let fifo = self.fifo(n);
                self.tx[fifo].extend(value.to_le_bytes());
            }
            0 | 4 | 8 | 12 | 0x14 | 0x18 | 0x24 | 0x38 | 0x800 | 0x804 | 0x810 | 0x814 | 0x81c
            | 0x834 | 0xe00 => return Err(Configuration),
            _ => return Err(Access),
        }
        Ok(())
    }

    /// Deliver an eight-byte SETUP to EP0 and cancel any outstanding control IN.
    ///
    /// # Errors
    /// Requires a live session, a remaining SETUP slot and enough receive FIFO space.
    pub fn deliver_setup(&mut self, setup: [u8; 8]) -> Result<(), RegisterError> {
        self.receive(0, &setup, true)
    }

    /// Deliver one acknowledged OUT packet to endpoint 0 through 8.
    ///
    /// # Errors
    /// Rejects absent endpoints, disconnected, stalled or unarmed transfers, oversize
    /// packets and insufficient receive FIFO space.
    pub fn deliver_out(&mut self, ep: usize, data: &[u8]) -> Result<(), RegisterError> {
        self.receive(ep, data, false)
    }

    fn receive(&mut self, n: usize, data: &[u8], setup: bool) -> Result<(), RegisterError> {
        if n >= ENDPOINTS {
            return Err(Access);
        }
        if data.len() > 64 {
            return Err(Configuration);
        }
        let len = data.len() as u32;
        if !self.online() || self.rx.len() as u32 + len.div_ceil(4) + 2 > self.rx_depth {
            return Err(State);
        }
        let ep = &mut self.output[n];
        let (kind, done, pid) = if setup {
            if ep.size >> 29 & 3 == 0 {
                return Err(State);
            }
            ep.size -= 1 << 29;
            ep.ctl &= !STALL;
            self.input[0].ctl = (self.input[0].ctl & !(STALL | ENABLE)) | NAK;
            self.input[0].size = 0;
            self.input[0].disable_pending = false;
            self.tx[0].clear();
            (6, Some(4u32), 0)
        } else {
            if self.global_out_nak {
                return Err(State);
            }
            let mps = ep.max_packet(n);
            if !ep.ready() || data.len() > mps {
                return Err(State);
            }
            let pid = if n == 0 { DATA1 } else { ep.ctl & DATA1 };
            let mut transfer_done = true;
            if n != 0 || len != 0 || ep.size & PKTCNT_MASK != 0 {
                if ep.ctl & ENABLE == 0 || ep.size & PKTCNT_MASK == 0 || ep.size & SIZE < len {
                    return Err(State);
                }
                ep.size -= PACKET + len;
                let rem_pkt = (ep.size & PKTCNT_MASK) >> 19;
                transfer_done = rem_pkt == 0 || data.len() < mps;
            }
            if n != 0 {
                ep.ctl ^= DATA1;
            }
            (2, transfer_done.then_some(3), pid)
        };
        if done.is_some() {
            ep.ctl |= NAK;
        }
        self.rx
            .push_back((kind << 17) | pid | (len << 4) | n as u32);
        for chunk in data.chunks(4) {
            let mut word = [0; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            self.rx.push_back(u32::from_le_bytes(word));
        }
        if let Some(done) = done {
            self.rx.push_back((done << 17) | n as u32);
        }
        Ok(())
    }

    /// Issue one IN token including host ACK. Return nothing if the packet is unavailable.
    pub fn take_in(&mut self, ep: usize) -> Option<Vec<u8>> {
        if !self.online() || ep >= ENDPOINTS {
            return None;
        }
        let fifo = self.fifo(ep);
        let input = &mut self.input[ep];
        let rem_bytes = (input.size & SIZE) as usize;
        let rem_pkts = (input.size & PKTCNT_MASK) >> 19;
        let mps = input.max_packet(ep);
        let len = rem_bytes.min(mps);
        if !input.ready()
            || input.disable_pending
            || input.ctl & ENABLE == 0
            || rem_pkts == 0
            || self.tx[fifo].len() < len.next_multiple_of(4)
        {
            return None;
        }
        let mut packet: Vec<_> = self.tx[fifo].drain(..len.next_multiple_of(4)).collect();
        packet.truncate(len);
        input.size -= PACKET + len as u32;
        if ep != 0 {
            input.ctl ^= DATA1;
        }
        if (input.size & PKTCNT_MASK) == 0 {
            input.size = 0;
            input.ctl = (input.ctl & !ENABLE) | NAK;
            input.int |= XFRC;
        }
        Some(packet)
    }
}
