//! Single task with a real interrupt-driven waker. Keel supplies the initial stack and zeroed BSS.
#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
use embassy_stm32::usart;
#[cfg(not(feature = "duplex"))]
use embassy_stm32::usart::{Error, UartRx};
use embassy_stm32::{bind_interrupts, dma, peripherals, rcc};

#[cfg(all(feature = "duplex", not(feature = "tx-dma")))]
mod duplex;
#[cfg(feature = "tx-dma")]
mod tx_dma;

bind_interrupts!(struct Irqs {
    #[cfg(feature = "dbus")]
    UART5 => usart::InterruptHandler<peripherals::UART5>;
    #[cfg(not(feature = "dbus"))]
    USART3 => usart::InterruptHandler<peripherals::USART3>;
    #[cfg(feature = "dbus")]
    DMA1_STREAM5 => dma::InterruptHandler<peripherals::DMA1_CH5>;
    #[cfg(not(feature = "dbus"))]
    DMA1_STREAM0 => dma::InterruptHandler<peripherals::DMA1_CH0>;
    #[cfg(feature = "duplex")]
    DMA1_STREAM1 => dma::InterruptHandler<peripherals::DMA1_CH1>;
});

static READY: AtomicBool = AtomicBool::new(false);

fn wake(_: *const ()) {
    READY.store(true, Ordering::Release);
}

fn raw(_: *const ()) -> RawWaker {
    RawWaker::new(
        core::ptr::null(),
        &RawWakerVTable::new(raw, wake, wake, |_| {}),
    )
}

fn marker<const ID: u8>(arg: usize) {
    // SAFETY: The linker script reserves this aligned DTCM word for the simulation host.
    unsafe { (0x2000_3f00 as *mut usize).write_volatile((usize::from(ID) << 16) | arg) }
}

#[cfg(not(feature = "dbus"))]
fn wait<F: Future>(future: F, cancel: bool, cx: &mut Context<'_>) -> Option<F::Output> {
    let mut future = pin!(future);
    READY.store(false, Ordering::Relaxed);
    loop {
        if let Poll::Ready(result) = future.as_mut().poll(cx) {
            return Some(result);
        }
        marker::<1>(0);
        if cancel {
            return None;
        }
        if !READY.swap(false, Ordering::Acquire) {
            // No runnable task. The host checks that all scheduled inputs have been delivered.
            marker::<99>(0);
            panic!();
        }
    }
}

#[cfg(not(feature = "dbus"))]
// SAFETY: The linker script names this unique symbol as the reset handler.
#[unsafe(no_mangle)]
pub extern "C" fn probe() -> ! {
    let mut config = embassy_stm32::Config::default();
    config.rcc.hsi48 = None;
    config.rcc.ls = rcc::LsConfig::off();
    let p = embassy_stm32::init(config);
    let mut config = usart::Config::default();
    config.baudrate = 1_000_000;
    #[cfg(not(feature = "duplex"))]
    let mut uart = UartRx::new(p.USART3, p.PD9, p.DMA1_CH0, Irqs, config).unwrap();
    #[cfg(feature = "duplex")]
    let (mut tx, mut uart) =
        usart::Uart::new(p.USART3, p.PD9, p.PD8, p.DMA1_CH1, p.DMA1_CH0, Irqs, config)
            .unwrap()
            .split();
    // SAFETY: Only this task owns these disjoint D2 SRAM buffers and the read-only
    // scenario byte. Each DMA transfer ends before its buffer is released.
    let (scenario, first, next) = unsafe {
        (
            (0x3000_0010 as *const u8).read_volatile(),
            &mut *(0x3000_0000 as *mut [u8; 4]),
            &mut *(0x3000_0008 as *mut [u8; 4]),
        )
    };
    // SAFETY: The vtable ignores its data pointer. All clones wake the one static task.
    let waker = unsafe { Waker::from_raw(raw(core::ptr::null())) };
    let cx = &mut Context::from_waker(&waker);
    marker::<0>(0);
    #[cfg(feature = "tx-dma")]
    tx_dma::overlap(scenario, &mut tx, &mut uart, first, next, cx);
    #[cfg(all(feature = "duplex", not(feature = "tx-dma")))]
    duplex::overlap(scenario, &mut tx, &mut uart, first, cx);
    #[cfg(not(feature = "duplex"))]
    {
        let result = if scenario == 2 {
            wait(uart.read(first), false, cx).map(|r| r.map(|()| first.len()))
        } else {
            wait(uart.read_until_idle(first), scenario == 1, cx)
        };
        let outcome = match result {
            None => 10,
            Some(Ok(n)) => n,
            Some(Err(Error::Framing)) => 11,
            Some(Err(Error::Noise)) => 12,
            Some(Err(Error::Overrun)) => 13,
            _ => panic!(),
        };
        marker::<2>(outcome);
    }
    #[cfg(not(feature = "tx-dma"))]
    wait(uart.read(next), false, cx).unwrap().unwrap();
    #[cfg(all(feature = "duplex", not(feature = "tx-dma")))]
    {
        tx.blocking_write(&[0xc3]).unwrap();
        wait(tx.flush(), false, cx).unwrap().unwrap();
    }
    // SAFETY: Keel stops at this breakpoint. Trap if execution resumes.
    unsafe { asm!("bkpt #42", "udf #0", options(noreturn, nostack)) }
}

#[cfg(feature = "dbus")]
mod receiver;

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    // SAFETY: Distinguish a guest panic from the normal stop and from an unsupported opcode.
    unsafe { asm!("bkpt #255", "udf #1", options(noreturn, nostack)) }
}
