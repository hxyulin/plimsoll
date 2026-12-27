//! Simulation only. The host initializes RAM and drives inputs at the marker stores.
#![no_std]
#![no_main]

use core::arch::asm;
use core::panic::PanicInfo;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
use embassy_stm32::adc::{Adc, SampleTime};
use embassy_stm32::gpio::{OutputType, Pull};
use embassy_stm32::rcc::mux::{Adcsel, Saisel, Usbsel};
use embassy_stm32::time::Hertz;
use embassy_stm32::timer::simple_pwm::{PwmPin, SimplePwm};
use embassy_stm32::{bind_interrupts, exti, i2c, interrupt, peripherals, rcc, spi, usb, wdg};
use embassy_usb_driver::{
    Bus, ControlPipe, Driver, Endpoint, EndpointIn, EndpointOut, EndpointType, Event,
};

bind_interrupts!(struct Irqs {
    EXTI0 => exti::InterruptHandler<interrupt::typelevel::EXTI0>;
    OTG_HS => usb::InterruptHandler<peripherals::USB_OTG_HS>;
});

fn marker(value: u32) {
    // SAFETY: The linker reserves this aligned DTCM word for the host.
    unsafe { (0x2000_3f00 as *mut u32).write_volatile(value) }
}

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

fn wait<F: Future>(future: F) -> F::Output {
    // SAFETY: One static task owns every wake. No vtable entry dereferences the data.
    let waker = unsafe { Waker::from_raw(raw(core::ptr::null())) };
    let mut future = pin!(future);
    READY.store(false, Ordering::Relaxed);
    loop {
        if let Poll::Ready(result) = future.as_mut().poll(&mut Context::from_waker(&waker)) {
            return result;
        }
        marker(1);
        assert!(READY.swap(false, Ordering::Acquire));
    }
}

fn done() -> ! {
    // SAFETY: Keel stops at this breakpoint. Trap if execution resumes.
    unsafe { asm!("bkpt #42", "udf #0", options(noreturn, nostack)) }
}

// SAFETY: The linker names this unique symbol as the reset handler.
#[unsafe(no_mangle)]
pub extern "C" fn probe() -> ! {
    let mut config = embassy_stm32::Config::default();
    config.rcc.ls = rcc::LsConfig::off();
    config.rcc.mux.spi123sel = Saisel::PER;
    config.rcc.mux.adcsel = Adcsel::PER;
    config.rcc.mux.usbsel = Usbsel::HSI48;
    let mut p = embassy_stm32::init(config);
    // SAFETY: The host initializes this reserved DTCM word before reset.
    let case = unsafe { (0x2000_3f04 as *const u32).read_volatile() };
    match case {
        0..=2 => {
            let mut spi = spi::Spi::new_blocking(p.SPI1, p.PA5, p.PA7, p.PA6, Default::default());
            marker(2);
            let mut rx = [0u8; 3];
            if case == 2 {
                spi.blocking_write(&[0xacu8; 20]).unwrap();
                marker(3);
            }
            let result = spi.blocking_transfer(&mut rx, &[0x12, 0x34, 0x56]);
            match case {
                0 => {
                    result.unwrap();
                    assert_eq!(rx, [0xed, 0xcb, 0xa9]);
                }
                1 => assert_eq!(result, Err(spi::Error::ModeFault)),
                _ => {
                    assert_eq!(result, Err(spi::Error::Overrun));
                    assert_eq!(spi.blocking_read(&mut rx), Err(spi::Error::Overrun));
                }
            }
            done()
        }
        3 => {
            let mut spi = spi::Spi::new_blocking_txonly(p.SPI1, p.PA5, p.PA7, Default::default());
            marker(2);
            spi.blocking_write(&[0xacu8; 20]).unwrap();
            done()
        }
        4..=7 => {
            let mut bus = i2c::I2c::new_blocking(p.I2C1, p.PB6, p.PB7, Default::default());
            marker(2);
            let result = bus.blocking_write(0x35, &[0x40, 0x41]);
            match case {
                4 => result.unwrap(),
                5 => assert_eq!(result, Err(i2c::Error::Nack)),
                6 => assert_eq!(result, Err(i2c::Error::Bus)),
                _ => assert_eq!(result, Err(i2c::Error::Arbitration)),
            }
            marker(3);
            bus.blocking_write(0x35, &[0x42]).unwrap();
            let mut buf = [0; 2];
            bus.blocking_read(0x35, &mut buf).unwrap();
            assert_eq!(buf, [1, 2]);
            bus.blocking_write_read(0x35, &[0x43], &mut buf).unwrap();
            assert_eq!(buf, [3, 4]);
            done()
        }
        8 => {
            let mut adc = Adc::new(p.ADC1);
            marker(2);
            assert_eq!(
                adc.blocking_read(&mut p.PA0, SampleTime::CYCLES32_5),
                0x1234
            );
            marker(3);
            assert_eq!(
                adc.blocking_read(&mut p.PA3, SampleTime::CYCLES32_5),
                0xabcd
            );
            done()
        }
        9 => {
            let mut a = SimplePwm::new(
                p.TIM1,
                Some(PwmPin::new(p.PA8, OutputType::PushPull)),
                None,
                None,
                None,
                Hertz(1_000),
                Default::default(),
            );
            let mut b = SimplePwm::new(
                p.TIM3,
                Some(PwmPin::new(p.PA6, OutputType::PushPull)),
                None,
                None,
                None,
                Hertz(1_000),
                Default::default(),
            );
            a.ch1().set_duty_cycle_percent(25);
            b.ch1().set_duty_cycle_percent(75);
            a.ch1().enable();
            b.ch1().enable();
            done()
        }
        10 => {
            let mut pin = exti::ExtiInput::new(p.PB0, p.EXTI0, Pull::Down, Irqs);
            wait(pin.wait_for_rising_edge());
            assert!(pin.is_high());
            marker(2);
            wait(pin.wait_for_falling_edge());
            assert!(pin.is_low());
            done()
        }
        11 => {
            let mut watchdog = wdg::IndependentWatchdog::new(p.IWDG1, 1_000_000);
            watchdog.unleash();
            marker(2);
            watchdog.pet();
            marker(3);
            watchdog.pet();
            done()
        }
        12 | 13 => {
            let mut mem = [0; 128];
            let mut driver = usb::Driver::new_fs(
                p.USB_OTG_HS,
                Irqs,
                p.PA12,
                p.PA11,
                &mut mem,
                Default::default(),
            );
            let mut tx = driver
                .alloc_endpoint_in(EndpointType::Bulk, None, 64, 0)
                .unwrap();
            let mut rx = driver
                .alloc_endpoint_out(EndpointType::Bulk, None, 64, 0)
                .unwrap();
            let (mut bus, mut ctrl) = driver.start(64);
            assert!(matches!(wait(bus.poll()), Event::PowerDetected));
            assert!(matches!(wait(bus.poll()), Event::Reset));
            assert_eq!(wait(ctrl.setup()), [0x80, 6, 0, 1, 0, 0, 8, 0]);
            wait(ctrl.data_in(&[18, 1, 0, 2, 0, 0, 0, 64], true, true)).unwrap();
            assert_eq!(wait(ctrl.setup()), [0, 5, 7, 0, 0, 0, 0, 0]);
            wait(ctrl.accept_set_address(7));
            assert_eq!(wait(ctrl.setup()), [0, 9, 1, 0, 0, 0, 0, 0]);
            bus.endpoint_set_enabled(tx.info().addr, true);
            bus.endpoint_set_enabled(rx.info().addr, true);
            wait(ctrl.accept());
            let mut data = [0; 64];
            let len = wait(rx.read(&mut data)).unwrap();
            assert_eq!(&data[..len], b"hello");
            wait(tx.write(&data[..len])).unwrap();
            marker(2);
            wait(tx.write(b"cancel")).unwrap();
            marker(3);
            bus.endpoint_set_enabled(tx.info().addr, case == 13);
            done()
        }
        _ => panic!(),
    }
}

#[panic_handler]
fn panic(info: &PanicInfo<'_>) -> ! {
    if let Some(loc) = info.location() {
        // SAFETY: Three reserved DTCM words let the host identify a guest panic.
        unsafe {
            (0x20003f08 as *mut u32).write_volatile(loc.line());
            (0x20003f0c as *mut u32).write_volatile(loc.file().as_ptr() as u32);
            (0x20003f10 as *mut u32).write_volatile(loc.file().len() as u32);
        }
    }
    // SAFETY: Distinguish a guest panic from the normal stop and from an unsupported opcode.
    unsafe { asm!("bkpt #255", "udf #1", options(noreturn, nostack)) }
}
