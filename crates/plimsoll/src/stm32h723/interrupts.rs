//! STM32H723 interrupt wiring. RM0468 Rev 3 Tables 7 and 140. PM0253 Rev 6
//! §§2.4.4–7, 4.3.4 and 4.4. The CPU owns PRIMASK, frame storage and vector fetches.

use super::dma::{Requests, Winner};
use super::{
    CanFrame, CanLevel, Dma1, DmaBeat, Exception, Fdcan1, Nvic, RegisterError, RxEvent, SysTick,
    usart3::Serial,
};

const VTOR: u32 = 0xe000_ed08;
const UART5_IRQ: u16 = 53;
const USART3_IRQ: u16 = 39;
const DMA1_IRQS: [u16; 8] = [11, 12, 13, 14, 15, 16, 17, 47];

/// A privileged interrupt subsystem with SysTick, PendSV, USART3, UART5, DMA1 and FDCAN1.
/// VTOR starts at the reset alias (zero). The caller maps the vector table
/// and supplies clock edges and serial requests at observable bus boundaries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Interrupts {
    vtor: u32,
    nvic: Nvic,
    systick: SysTick,
    dma: Dma1,
    usart: Serial<0x4000_4800>,
    uart5: Serial<0x4000_5000>,
    fdcan: Fdcan1,
}

impl Interrupts {
    /// Read one absolute MMIO address. Reading SysTick CTRL consumes COUNTFLAG.
    /// Reading either RDR removes the oldest available character.
    ///
    /// # Errors
    ///
    /// Returns the addressed register's diagnostic for unsupported reads.
    pub fn read(&mut self, addr: u32, dst: &mut [u8]) -> Result<(), RegisterError> {
        match addr {
            0x4000_a000..=0x4000_a3ff | 0x4000_ac00..=0x4000_d3ff if dst.len() == 4 => {
                dst.copy_from_slice(&self.fdcan.read32(addr)?.to_le_bytes());
                Ok(())
            }
            VTOR if dst.len() == 4 => {
                dst.copy_from_slice(&self.vtor.to_le_bytes());
                Ok(())
            }
            0x4000_4800..=0x4000_4bff => {
                self.usart.read(addr, dst)?;
                self.sample_usart()
            }
            0x4000_5000..=0x4000_53ff => {
                self.uart5.read(addr, dst)?;
                self.sample_uart5()
            }
            0xe000_e010..=0xe000_e01f => self.systick.read(addr, dst),
            0x4002_0000..=0x4002_03ff | 0x4002_0800..=0x4002_0bff => self.dma.read(addr, dst),
            _ => self.nvic.read(addr, dst),
        }
    }

    /// Write one absolute MMIO address. Changes to peripheral flags and enables
    /// immediately change the sampled interrupt line.
    ///
    /// # Errors
    ///
    /// Rejects unsupported operations and vector tables misaligned for this part.
    pub fn write(&mut self, addr: u32, src: &[u8]) -> Result<(), RegisterError> {
        match addr {
            0x4000_a000..=0x4000_a3ff | 0x4000_ac00..=0x4000_d3ff => {
                let value = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
                self.fdcan.write32(addr, value)?;
                self.sample_fdcan()
            }
            VTOR => {
                let value = u32::from_le_bytes(src.try_into().map_err(|_| RegisterError::Access)?);
                // IRQ 162 requires 179 vector slots, rounded to 256 words (§2.4.4).
                if value & 0x3ff != 0 {
                    return Err(RegisterError::Configuration);
                }
                self.vtor = value;
                Ok(())
            }
            0x4000_4800..=0x4000_4bff => {
                self.usart.write(addr, src)?;
                self.sample_usart()
            }
            0x4000_5000..=0x4000_53ff => {
                self.uart5.write(addr, src)?;
                self.sample_uart5()
            }
            0xe000_e010..=0xe000_e01f => self.systick.write(addr, src),
            0x4002_0000..=0x4002_03ff | 0x4002_0800..=0x4002_0bff => {
                self.dma.write(addr, src)?;
                self.sample_dma()
            }
            _ => self.nvic.write(addr, src),
        }
    }

    /// Supply clock edges through the next observation or service boundary.
    /// Multiple SysTick requests coalesce in the pending bit independently of COUNTFLAG.
    ///
    /// # Errors
    ///
    /// Propagates a failure to pend the timer exception.
    pub fn advance(
        &mut self,
        processor_cycles: u64,
        reference_cycles: u64,
    ) -> Result<(), RegisterError> {
        if self.systick.advance(processor_cycles, reference_cycles) {
            self.nvic.pend(Exception::SysTick)?;
        }
        Ok(())
    }

    /// Observe the USART3 TX pin before external routing, or `None` when disabled.
    pub fn usart3_tx_high(&self) -> Option<bool> {
        self.usart.tx_high()
    }

    /// Advance USART3 transmission by sixteenths of a bit, independent of RX and CPU time.
    /// The caller supplies elapsed samples after transmitter startup.
    ///
    /// # Errors
    ///
    /// Propagates failure to sample the shared USART3 interrupt line.
    pub fn advance_usart3_tx(&mut self, samples: u32) -> Result<(), RegisterError> {
        self.usart.advance_tx(samples);
        self.sample_usart()
    }

    /// Supply one completed USART3 line event. DMA service is a separate bus operation.
    ///
    /// # Errors
    ///
    /// Rejects a disabled receiver and error inputs outside DMA reception.
    pub fn usart3_input(&mut self, event: RxEvent) -> Result<(), RegisterError> {
        self.usart.input(event)?;
        self.sample_usart()
    }

    /// Supply one completed UART5 line event.
    ///
    /// # Errors
    ///
    /// Rejects disabled reception, incompatible frames and errors outside DMA mode.
    pub fn uart5_input(&mut self, event: RxEvent) -> Result<(), RegisterError> {
        self.uart5.input(event)?;
        self.sample_uart5()
    }

    fn sample_uart5(&mut self) -> Result<(), RegisterError> {
        self.nvic.set_level(UART5_IRQ, self.uart5.irq_asserted())
    }

    /// Service one UART5 request with the same acknowledgement rules as USART3.
    ///
    /// # Errors
    ///
    /// Propagates interrupt sampling failures.
    pub fn service_uart5_dma(
        &mut self,
        write: impl FnOnce(u32, u8) -> bool,
    ) -> Result<bool, RegisterError> {
        let Some(byte) = self.uart5.request() else {
            return Ok(false);
        };
        let requests = Requests {
            uart5_rx: Some(byte),
            ..Requests::default()
        };
        let acknowledged = self
            .dma
            .arbitrate(requests, |_| unreachable!(), write)
            .is_some();
        self.sample_dma()?;
        if acknowledged {
            self.uart5.pop();
            self.sample_uart5()?;
        }
        Ok(acknowledged)
    }

    fn sample_fdcan(&mut self) -> Result<(), RegisterError> {
        let [it0, it1] = self.fdcan.lines();
        self.nvic.set_level(19, it0)?;
        self.nvic.set_level(21, it1)
    }

    /// Supply nominal FDCAN1 samples.
    ///
    /// # Errors
    /// Propagates interrupt sampling failures.
    pub fn fdcan1_bits(&mut self, level: CanLevel, bits: u32) -> Result<(), RegisterError> {
        self.fdcan.observe_bits(level, bits);
        self.sample_fdcan()
    }

    /// Resolve one FDCAN1 frame boundary. See [Fdcan1::arbitrate].
    ///
    /// # Errors
    /// Propagates frame and interrupt diagnostics.
    pub fn fdcan1_arbitrate(
        &mut self,
        peer: Option<&CanFrame>,
    ) -> Result<Option<CanFrame>, RegisterError> {
        let sent = self.fdcan.arbitrate(peer)?;
        self.sample_fdcan()?;
        Ok(sent)
    }

    /// Fail the next FDCAN1 attempt with a bit-zero error.
    ///
    /// # Errors
    /// Requires an eligible frame. Propagates interrupt diagnostics.
    pub fn fdcan1_tx_bit_error(&mut self) -> Result<(), RegisterError> {
        self.fdcan.tx_bit_error()?;
        self.sample_fdcan()
    }

    fn sample_usart(&mut self) -> Result<(), RegisterError> {
        self.nvic.set_level(USART3_IRQ, self.usart.irq_asserted())
    }

    /// Grant one beat, arbitrated across USART3 RX, USART3 TX and UART5 RX. A failed read (None) or write (false)
    /// stops the winning stream with TEIF. Returns false if no request was eligible.
    ///
    /// # Errors
    /// Propagates USART access or interrupt sampling errors.
    pub fn grant_dma(
        &mut self,
        read: impl FnOnce(u32) -> Option<u8>,
        write: impl FnOnce(u32, u8) -> bool,
    ) -> Result<bool, RegisterError> {
        let requests = Requests {
            usart3_rx: self.usart.request(),
            usart3_tx: self.usart.tx_request(),
            uart5_rx: self.uart5.request(),
        };
        match self.dma.arbitrate(requests, read, write) {
            None => return Ok(false),
            Some(Winner::Uart5Receive) => self.uart5.pop(),
            Some(Winner::Usart3(DmaBeat::Receive)) => self.usart.pop(),
            Some(Winner::Usart3(DmaBeat::Transmit(byte))) => {
                self.usart.write(0x4000_4828, &[byte])?;
            }
            Some(Winner::Usart3(DmaBeat::ReadError)) => {}
        }
        self.sample_dma()?;
        self.sample_usart()?;
        self.sample_uart5()?;
        Ok(true)
    }

    /// Service at most one pending receive request. Acknowledgement consumes the
    /// oldest character even if its subsequent SRAM write fails.
    ///
    /// # Errors
    ///
    /// Propagates failure to sample either peripheral's interrupt line.
    pub fn service_usart3_dma(
        &mut self,
        write: impl FnOnce(u32, u8) -> bool,
    ) -> Result<bool, RegisterError> {
        let Some(byte) = self.usart.request() else {
            return Ok(false);
        };
        let acknowledged = self.usart3_rx(byte, write)?;
        if acknowledged {
            self.usart.pop();
            self.sample_usart()?;
        }
        Ok(acknowledged)
    }

    /// Inject a request directly at DMA, bypassing the USART receiver. Use
    /// [Self::service_usart3_dma] for FIFO reception. The callback writes into DMA-accessible
    /// memory and reports bus success. A false return value from this method
    /// means the stream did not acknowledge the request.
    ///
    /// # Errors
    ///
    /// Propagates a failure to sample the interrupt line. A DMA bus error
    /// is observable in LISR and on the line when its interrupt is enabled.
    pub fn usart3_rx(
        &mut self,
        byte: u8,
        write: impl FnOnce(u32, u8) -> bool,
    ) -> Result<bool, RegisterError> {
        let consumed = self.dma.usart3_rx(byte, write);
        self.sample_dma()?;
        Ok(consumed)
    }

    fn sample_dma(&mut self) -> Result<(), RegisterError> {
        for (i, &irq) in DMA1_IRQS.iter().enumerate() {
            self.nvic.set_level(irq, self.dma.level(i))?;
        }
        Ok(())
    }

    /// Return the eligible exception and address of its vector word.
    /// Failed vector fetches and failed stacking must leave this request pending.
    pub fn select(&self, primask: bool) -> Option<(Exception, u32)> {
        let source = self.nvic.select(primask)?;
        Some((source, self.vtor + 4 * u32::from(source.number())))
    }

    /// Confirm successful CPU entry before executing the first handler instruction.
    ///
    /// # Errors
    ///
    /// Rejects requests that are no longer eligible.
    pub fn accept(&mut self, source: Exception, primask: bool) -> Result<(), RegisterError> {
        self.nvic.accept(source, primask)
    }

    /// Current handler, or [None] while in Thread mode.
    pub fn active(&self) -> Option<Exception> {
        self.nvic.active()
    }

    /// Confirm a successful exception return before selecting the next handler.
    ///
    /// # Errors
    ///
    /// Rejects returns from any context other than the current handler.
    pub fn complete(&mut self, source: Exception) -> Result<(), RegisterError> {
        self.nvic.complete(source)
    }
}
