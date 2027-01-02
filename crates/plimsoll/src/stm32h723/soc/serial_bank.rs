//! RM0468 Rev 3 Tables 7, 118, 140, 418 and §§53.5–8. DS13313 Rev 5 Table 8.
use super::{GpioBanks, RegisterError, RxEvent};
use RegisterError::{Access, Configuration, State};
use std::collections::VecDeque;

pub(super) struct Route {
    pub base: u32,
    pub enr: u32,
    pub bit: u32,
    pub irq: u16,
    pub rx: u8,
    tx_pin: (u8, u8, u8),
    de: Option<(u8, u8)>,
}
pub(super) const PORTS: [Route; 8] = [
    Route {
        base: 0x4001_1000,
        enr: 0xf0,
        bit: 4,
        irq: 37,
        rx: 41,
        tx_pin: (0, 9, 7),
        de: None,
    },
    Route {
        base: 0x4000_4400,
        enr: 0xe8,
        bit: 17,
        irq: 38,
        rx: 43,
        tx_pin: (3, 5, 7),
        de: Some((3, 4)),
    },
    Route {
        base: 0x4000_4800,
        enr: 0xe8,
        bit: 18,
        irq: 39,
        rx: 45,
        tx_pin: (3, 8, 7),
        de: Some((1, 14)),
    },
    Route {
        base: 0x4000_5000,
        enr: 0xe8,
        bit: 20,
        irq: 53,
        rx: 65,
        tx_pin: (2, 12, 8),
        de: None,
    },
    Route {
        base: 0x4000_7800,
        enr: 0xe8,
        bit: 30,
        irq: 82,
        rx: 79,
        tx_pin: (4, 8, 7),
        de: None,
    },
    Route {
        base: 0x4000_7c00,
        enr: 0xe8,
        bit: 31,
        irq: 83,
        rx: 81,
        tx_pin: (4, 1, 8),
        de: None,
    },
    Route {
        base: 0x4001_1800,
        enr: 0xf0,
        bit: 6,
        irq: 155,
        rx: 116,
        tx_pin: (3, 15, 11),
        de: None,
    },
    Route {
        base: 0x4001_1c00,
        enr: 0xf0,
        bit: 7,
        irq: 156,
        rx: 118,
        tx_pin: (4, 3, 11),
        de: None,
    },
];
const FIFO: u32 = 1 << 29;
const TC: u32 = 64;
const TXFE: u32 = 1 << 23;
const ABREN: u32 = 1 << 20;
const ONEBIT: u32 = 1 << 11;
const DEM: u32 = 1 << 14;
const DEP: u32 = 1 << 15;
const PARITY: u32 = 1 << 10;
const GUARDS: u32 = 0x03ff_0000;

#[derive(Clone, Debug, Default)]
struct Port {
    cr1: u32,
    cr2: u32,
    cr3: u32,
    brr: u32,
    presc: u32,
    flags: u32,
    rx: VecDeque<u8>,
    tx: VecDeque<u8>,
    shift: Option<u8>,
    remaining: u32,
    release: u32,
    idle: u32,
    rx_busy: bool,
    fraction: u64,
    completed: VecDeque<u8>,
}

impl Port {
    fn depth(&self) -> usize {
        if self.cr1 & FIFO != 0 { 16 } else { 1 }
    }

    fn transmitting(&self) -> bool {
        self.cr1 & 9 == 9
    }

    fn receiving(&self) -> bool {
        self.cr1 & 5 == 5
    }

    fn status(&self) -> u32 {
        let mut flags = self.flags;
        if self.transmitting() {
            flags |= 1 << 21
        }
        if self.receiving() {
            flags |= 1 << 22
        }
        if !self.rx.is_empty() {
            flags |= 32
        }
        if self.tx.len() < self.depth() {
            flags |= 128
        }
        if self.cr1 & FIFO != 0 {
            if self.rx.len() == 17 {
                flags |= 1 << 24
            }
            if self.rx.len() >= 2 {
                flags |= 1 << 26
            }
            if self.tx.len() <= 14 && self.cr1 & 1 != 0 {
                flags |= 1 << 27
            }
        }
        flags
    }

    fn irq(&self) -> bool {
        let sr = self.status();
        self.cr1 & 1 != 0
            && (self.cr1 & sr & 0xf0 != 0
                || self.cr1 & 256 != 0 && sr & 1 != 0
                || self.cr1 & 32 != 0 && sr & 8 != 0
                || self.cr3 & 1 != 0 && sr & 14 != 0
                || self.cr1 & (1 << 30) != 0 && sr & TXFE != 0
                || self.cr1 & (1 << 31) != 0 && sr & (1 << 24) != 0
                || self.cr3 & (1 << 23) != 0 && sr & (1 << 27) != 0
                || self.cr3 & (1 << 28) != 0 && sr & (1 << 26) != 0)
    }

    fn samples(&self) -> u32 {
        16 * (10 + u32::from(self.cr1 & PARITY != 0) + u32::from(self.cr2 & 0x2000 != 0))
    }

    fn guard(&self, shift: u32) -> u32 {
        if self.cr3 & DEM != 0 {
            self.cr1 >> shift & 31
        } else {
            0
        }
    }

    fn start(&mut self, lead: u32) {
        self.shift = self.tx.pop_front();
        self.remaining = self.samples() + lead;
        if self.tx.is_empty() && self.cr1 & FIFO != 0 {
            self.flags |= TXFE;
        }
    }

    fn send(&mut self, byte: u8) -> Result<(), RegisterError> {
        if !self.transmitting() || self.tx.len() == self.depth() {
            return Err(State);
        }
        self.flags &= !(TC | TXFE);
        self.tx.push_back(byte);
        if self.shift.is_none() {
            // A write during DEDT waits out both guard times (§53.8.1).
            let lead = self.release + self.guard(21);
            self.release = 0;
            self.start(lead);
        }
        Ok(())
    }

    fn advance(&mut self, mut samples: u32) {
        if self.idle != 0 && !self.rx_busy {
            self.idle = self.idle.saturating_sub(samples);
            if self.idle == 0 {
                self.flags |= 16;
            }
        }
        while let Some(byte) = self.shift {
            if samples < self.remaining {
                self.remaining -= samples;
                return;
            }
            samples -= self.remaining;
            self.completed.push_back(byte);
            if self.tx.is_empty() {
                self.shift = None;
                if self.cr1 & FIFO == 0 || self.flags & TXFE != 0 {
                    self.flags |= TC;
                }
                self.release = self.guard(16);
            } else {
                self.start(0)
            }
        }
        self.release = self.release.saturating_sub(samples);
    }

    fn de_high(&self) -> Option<bool> {
        (self.transmitting() && self.cr3 & DEM != 0)
            .then_some((self.shift.is_some() || self.release != 0) ^ (self.cr3 & DEP != 0))
    }

    fn tx_high(&self) -> Option<bool> {
        if !self.transmitting() {
            return None;
        }
        let high = self.shift.is_none_or(|byte| {
            if self.remaining > self.samples() {
                return true;
            }
            match (self.samples() - self.remaining) / 16 {
                0 => false,
                n @ 1..=8 => byte & (1 << (n - 1)) != 0,
                9 if self.cr1 & PARITY != 0 => byte.count_ones() % 2 != 0,
                _ => true,
            }
        });
        Some(high ^ (self.cr2 & (1 << 17) != 0))
    }

    fn receive(&mut self, byte: u8) {
        // RM0468 §53.8.9. RDR holds one character in addition to the FIFO.
        if self.rx.len() == self.depth() + usize::from(self.cr1 & FIFO != 0) {
            self.flags |= 8;
        } else {
            self.rx.push_back(byte)
        }
        self.idle = self.samples();
    }
}

/// Eight independent asynchronous ports. Port arguments are absolute base addresses.
/// The SoC supplies the RCC inputs. Events are at the peripheral side of the pin mux.
#[derive(Clone, Debug)]
pub struct SerialBank {
    ports: [Port; 8],
}

impl Default for SerialBank {
    fn default() -> Self {
        Self {
            ports: core::array::from_fn(|_| Port {
                flags: TC,
                ..Port::default()
            }),
        }
    }
}

pub(super) fn index(base: u32) -> Result<usize, RegisterError> {
    PORTS.iter().position(|p| p.base == base).ok_or(Access)
}

impl SerialBank {
    pub(super) fn reset(&mut self, i: usize) {
        self.ports[i] = Port {
            flags: TC,
            ..Port::default()
        };
    }

    /// Read an absolute register address. RDR consumes the oldest byte.
    pub fn read32(&mut self, addr: u32) -> Result<u32, RegisterError> {
        let p = &mut self.ports[index(addr & !1023)?];
        Ok(match addr & 1023 {
            0 => p.cr1,
            4 => p.cr2,
            8 => p.cr3,
            12 => p.brr,
            28 => p.status(),
            36 => p.rx.pop_front().unwrap_or_default().into(),
            44 => p.presc,
            _ => return Err(Access),
        })
    }

    /// Configure 8N1, 8N2 or even parity with eight data bits, or enqueue one byte.
    /// Reject protected changes, unsupported modes and full transmit FIFOs.
    pub fn write32(&mut self, addr: u32, value: u32) -> Result<(), RegisterError> {
        let i = index(addr & !1023)?;
        let p = &mut self.ports[i];
        let enabled = p.cr1 & 1 != 0;
        match addr & 1023 {
            0 => {
                if value & !(GUARDS | 0xe000_15fd) != 0
                    || value & GUARDS != 0 && PORTS[i].de.is_none()
                {
                    return Err(Configuration);
                }
                if enabled && (p.cr1 ^ value) & (GUARDS | FIFO | 0x1400) != 0 {
                    return Err(State);
                }
                if value & 1 != 0 && (p.brr < 16 || !matches!(value & 0x1400, 0 | 0x1400)) {
                    return Err(Configuration);
                }
                if value & 1 == 0 {
                    p.rx.clear();
                    p.tx.clear();
                    p.shift = None;
                    p.release = 0;
                    p.idle = 0;
                    p.flags = TC;
                    p.fraction = 0;
                } else if enabled && (value ^ p.cr1) & 12 != 0 {
                    return Err(State);
                }
                if value & FIFO != 0 && !enabled {
                    p.flags |= TXFE
                }
                if value & FIFO == 0 {
                    p.flags &= !TXFE
                }
                p.cr1 = value;
            }
            // RM0468 §53.8.2 & ES0491 Rev 9 §2.19.4: CR2 (including ABREN) cannot be modified
            // while UE is set, preventing mid-reception ABREN clears.
            4 | 12 | 44 if enabled => return Err(State),
            4 if value & !(ABREN | 0x2_2000) == 0 => p.cr2 = value,
            8 => {
                if value & !(DEM | DEP | ONEBIT | 0x1080_00c1) != 0
                    || value & (DEM | DEP) != 0 && PORTS[i].de.is_none()
                {
                    return Err(Configuration);
                }
                if enabled && (p.cr3 ^ value) & (DEM | DEP | ONEBIT) != 0 {
                    return Err(State);
                }
                p.cr3 = value;
            }
            12 if value <= 65535 => p.brr = value,
            32 if value <= 255 => {
                p.flags &= !(value & 0x5f);
                if value & 32 != 0 {
                    p.flags &= !TXFE
                }
            }
            40 => p.send(value.try_into().map_err(|_| Configuration)?)?,
            44 if value <= 11 => p.presc = value,
            4 | 12 | 32 | 44 => return Err(Configuration),
            _ => return Err(Access),
        }
        Ok(())
    }

    /// Supply an observation to a running receiver. Invalid 8E2 frames are rejected.
    pub fn input(&mut self, base: u32, event: RxEvent) -> Result<(), RegisterError> {
        let p = &mut self.ports[index(base)?];
        if !p.receiving() {
            return Err(State);
        }
        match event {
            RxEvent::Byte(byte) => p.receive(byte),
            RxEvent::Idle => {
                if p.idle != 0 {
                    p.flags |= 16;
                    p.idle = 0
                }
            }
            RxEvent::FramingError => p.flags |= 2,
            // ES0491 Rev 9 §2.19.5: START-bit noise sets ISR.NE even when CR3.ONEBIT = 1.
            RxEvent::Noise => p.flags |= 4,
            RxEvent::Frame8E2(bits) => {
                if p.cr1 & PARITY == 0 || p.cr2 & 0x2000 == 0 || bits & !0xffe != 0 {
                    return Err(Configuration);
                }
                let errors =
                    ((bits & 0x3fe).count_ones() % 2) | (u32::from(bits & 0x400 == 0) << 1);
                if errors == 0 {
                    p.receive((bits >> 1) as u8)
                } else {
                    p.flags |= errors
                }
            }
        }
        Ok(())
    }

    /// Advance a port by oversampling ticks, including DE assertion and release.
    pub fn advance_samples(&mut self, base: u32, samples: u32) -> Result<(), RegisterError> {
        self.ports[index(base)?].advance(samples);
        Ok(())
    }

    pub(super) fn advance_us(&mut self, i: usize, us: u32, hz: u64) {
        let p = &mut self.ports[i];
        if p.cr1 & 1 == 0 {
            return;
        }
        let prescaler = [1, 2, 4, 6, 8, 10, 12, 16, 32, 64, 128, 256][p.presc as usize];
        let divisor = u64::from(p.brr) * prescaler * 1_000_000;
        let total = u128::from(hz) * u128::from(us) * 16 + u128::from(p.fraction);
        p.fraction = (total % u128::from(divisor)) as u64;
        p.advance((total / u128::from(divisor)).min(u32::MAX.into()) as u32);
    }

    /// Record whether an external transmitter is currently shifting a frame onto RX.
    /// While busy, the receiver's IDLE line detector does not advance (RM0468 §53.5.12).
    pub fn set_rx_busy(&mut self, base: u32, busy: bool) -> Result<(), RegisterError> {
        self.ports[index(base)?].rx_busy = busy;
        Ok(())
    }

    /// Remove one completed transmit character, after its stop bits.
    pub fn take_tx(&mut self, base: u32) -> Result<Option<u8>, RegisterError> {
        Ok(self.ports[index(base)?].completed.pop_front())
    }

    /// Physical DE polarity before AF7 selection. None means the driver is disconnected.
    pub fn de_high(&self, base: u32) -> Result<Option<bool>, RegisterError> {
        Ok(self.ports[index(base)?].de_high())
    }

    /// Return asserted NVIC lines in port order.
    pub fn pending_irqs(&self) -> impl Iterator<Item = u16> + '_ {
        self.ports
            .iter()
            .zip(PORTS)
            .filter_map(|(p, r)| p.irq().then_some(r.irq))
    }

    /// Return active RX and TX request numbers respectively.
    pub fn dma_requests(&self, base: u32) -> Result<[Option<u8>; 2], RegisterError> {
        let i = index(base)?;
        let p = &self.ports[i];
        let rx = PORTS[i].rx;
        Ok([
            (p.receiving() && p.cr3 & 64 != 0 && !p.rx.is_empty()).then_some(rx),
            (p.transmitting() && p.cr3 & 128 != 0 && p.tx.len() < p.depth()).then_some(rx + 1),
        ])
    }

    pub(super) fn irq(&self, index: usize) -> bool {
        self.ports[index].irq()
    }

    pub(super) fn front(&self, i: usize) -> Option<u8> {
        self.ports[i].rx.front().copied()
    }

    pub(super) fn drive(&self, i: usize, gpio: &mut GpioBanks, active: bool) {
        let r = &PORTS[i];
        let p = &self.ports[i];
        let (port, pin, af) = r.tx_pin;
        gpio.set_alternate(port, pin, af, if active { p.tx_high() } else { None })
            .expect("valid TX route");
        if let Some((port, pin)) = r.de {
            gpio.set_alternate(port, pin, 7, if active { p.de_high() } else { None })
                .expect("valid DE route");
        }
    }
}
