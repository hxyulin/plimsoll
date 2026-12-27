//! Fleet's length and error policy. The host observes each decision before rearming.
use super::{
    Context, Error, Irqs, Ordering, Poll, READY, UartRx, Waker, marker, pin, raw, rcc, usart,
};

// SAFETY: The linker script names this unique symbol as the reset handler.
#[unsafe(no_mangle)]
pub extern "C" fn probe() -> ! {
    let mut config = embassy_stm32::Config::default();
    config.rcc.hsi48 = None;
    config.rcc.ls = rcc::LsConfig::off();
    let p = embassy_stm32::init(config);
    let mut config = usart::Config::default();
    config.baudrate = 100_000;
    config.parity = usart::Parity::ParityEven;
    config.stop_bits = usart::StopBits::STOP2;
    let mut rx = UartRx::new(p.UART5, p.PD2, p.DMA1_CH0, Irqs, config).unwrap();
    // SAFETY: Only this task owns the D2 buffer. Each DMA read ends before reuse.
    let bytes = unsafe { &mut *(0x3000_0000 as *mut [u8; 36]) };
    // SAFETY: The static task and its waker live for the entire replay.
    let waker = unsafe { Waker::from_raw(raw(core::ptr::null())) };
    let cx = &mut Context::from_waker(&waker);
    marker::<0>(0);
    'receive: loop {
        READY.store(false, Ordering::Relaxed);
        let result = {
            let mut read = pin!(rx.read_until_idle(bytes));
            loop {
                if let Poll::Ready(result) = read.as_mut().poll(cx) {
                    break result;
                }
                marker::<1>(0);
                while !READY.swap(false, Ordering::Acquire) {
                    marker::<99>(0);
                    // SAFETY: The host owns this separate deadline input in SRAM1.
                    if unsafe { (0x3000_0024 as *const u8).read_volatile() } != 0 {
                        marker::<5>(0);
                        continue 'receive;
                    }
                }
            }
        };
        match result {
            Ok(18) => marker::<2>(18),
            Ok(n) => marker::<3>(n),
            Err(Error::Framing) => marker::<4>(2),
            Err(Error::Overrun) => marker::<4>(8),
            Err(Error::Parity) => marker::<4>(1),
            _ => panic!(),
        }
    }
}
