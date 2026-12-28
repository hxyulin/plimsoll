//! RM0468 Rev 3 §§12.4.2–5, 12.4.7, 20.5, 20.6.1–3, 20.6.18, 20.6.20 and Tables 140, 144.
//! DS13313 Rev 5, pinouts and pin descriptions, identifies the bonded GPIO pins.

use super::RegisterError;

/// GPIO lines 0–15 of CPU1 EXTI. Offsets are relative to EXTI, with SYSCFG at 0x400.
/// The caller supplies the SYSCFG clock and reset. Pin levels start low.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Exti {
    routes: [u32; 4],
    cccsr: u32,
    csi_running: bool,
    levels: [u16; 11],
    rising: u32,
    falling: u32,
    mask: u32,
    pending: u32,
}

impl Default for Exti {
    fn default() -> Self {
        Self {
            routes: [0; 4],
            cccsr: 0,
            csi_running: false,
            levels: [0; 11],
            rising: 0,
            falling: 0,
            mask: 0xffc0_0000,
            pending: 0,
        }
    }
}

fn valid_pin(port: u8, pin: u8) -> bool {
    match port {
        0..=7 => pin < 16,
        9 => (8..=11).contains(&pin),
        10 => pin < 3,
        _ => false,
    }
}

impl Exti {
    /// Update the CSI clock input to the I/O compensation cell (RM0468 Rev 3 §11.3.11).
    pub fn set_csi_running(&mut self, running: bool) {
        self.csi_running = running;
    }

    /// Reset SYSCFG without resetting the EXTI trigger, pending or pin state.
    pub fn reset_syscfg(&mut self) {
        self.routes = [0; 4];
        self.cccsr = 0;
    }

    /// Read one implemented word. SWIER1 always reads zero.
    pub fn read32(&self, offset: u32) -> Result<u32, RegisterError> {
        Ok(match offset {
            0 => self.rising,
            4 => self.falling,
            8 => 0,
            0x80 => self.mask,
            0x88 => self.pending,
            0x408 | 0x40c | 0x410 | 0x414 => self.routes[((offset - 0x408) / 4) as usize],
            0x420 => self.cccsr | (u32::from(self.cccsr & 1 != 0 && self.csi_running) << 8),
            0x748 => 0, // RM0468 Rev 3 §12.4.26. CPU_FREQ_BOOST disabled.
            _ => return Err(RegisterError::Access),
        })
    }

    /// Write a word. Reject unsupported lines, routes and offsets before mutation.
    /// IMR1 retains the upper mask bits but only GPIO lines can generate requests.
    pub fn write32(&mut self, offset: u32, value: u32) -> Result<(), RegisterError> {
        match offset {
            0 | 4 | 8 | 0x88 if value > 0xffff => return Err(RegisterError::Configuration),
            0 => self.rising = value,
            4 => self.falling = value,
            // RM0468 Rev 3 §20.5.5; confirmed on STM32H723VG Rev Z silicon.
            8 => self.pending |= value & (self.rising | self.falling) & self.mask,
            0x80 => self.mask = value,
            0x88 => self.pending &= !value,
            0x408 | 0x40c | 0x410 | 0x414 => {
                let first = (offset - 0x408) as u8;
                if value > 0xffff
                    || (0..4).any(|i| !valid_pin(((value >> (4 * i)) & 15) as u8, first + i))
                {
                    return Err(RegisterError::Configuration);
                }
                self.routes[usize::from(first / 4)] = value;
            }
            0x420 if value & !0x1_0103 == 0 => self.cccsr = value & 0x1_0003,
            0x420 => return Err(RegisterError::Configuration),
            _ => return Err(RegisterError::Access),
        }
        Ok(())
    }

    /// Set an input level. Port A is 0. Unrouted changes update the input history only.
    /// Reject invalid port and pin numbers without changing any level.
    pub fn set_pin_level(&mut self, port: u8, pin: u8, high: bool) -> Result<(), RegisterError> {
        if !valid_pin(port, pin) {
            return Err(RegisterError::Configuration);
        }
        let route = self.routes[usize::from(pin / 4)] >> (4 * (pin % 4)) & 15;
        let levels = &mut self.levels[usize::from(port)];
        let bit = 1u16 << pin;
        if (*levels & bit != 0) != high {
            *levels ^= bit;
            if route == u32::from(port) {
                let trigger = if high { self.rising } else { self.falling };
                self.pending |= u32::from(bit) & trigger & self.mask;
            }
        }
        Ok(())
    }

    /// Iterate asserted external IRQ numbers in ascending order, once per shared line.
    pub fn pending_irqs(&self) -> impl Iterator<Item = u8> {
        let pending = self.pending & self.mask;
        [
            (1, 6),
            (2, 7),
            (4, 8),
            (8, 9),
            (16, 10),
            (0x03e0, 23),
            (0xfc00, 40),
        ]
        .into_iter()
        .filter_map(move |(mask, irq)| (pending & mask != 0).then_some(irq))
    }
}
