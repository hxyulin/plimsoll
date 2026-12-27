//! Single task with a real interrupt-driven waker. Keel supplies the initial stack and zeroed BSS.
#![no_std]
#![no_main]

use can::{
    CanConfigurator, Frame, RxBuf, TxBuf,
    config::{NominalBitTiming, TxBufferMode},
};
use core::arch::asm;
use core::num::{NonZeroU8, NonZeroU16};
use core::panic::PanicInfo;
use core::pin::pin;
use core::sync::atomic::{AtomicBool, Ordering};
use core::task::{Context, Poll, RawWaker, RawWakerVTable, Waker};
use embassy_stm32::{bind_interrupts, can, peripherals, rcc, time::Hertz};
use rcc::{Hse, HseMode, Pll, PllDiv, PllMul, PllPreDiv, PllSource, mux::Fdcansel};

bind_interrupts!(struct Irqs {
    FDCAN1_IT0 => can::IT0InterruptHandler<peripherals::FDCAN1>;
    FDCAN1_IT1 => can::IT1InterruptHandler<peripherals::FDCAN1>;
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

// SAFETY: The linker script names this unique symbol as the reset handler.
#[unsafe(no_mangle)]
pub extern "C" fn probe() -> ! {
    let mut config = embassy_stm32::Config::default();
    config.rcc.hsi48 = None;
    config.rcc.ls = rcc::LsConfig::off();
    config.rcc.hse = Some(Hse {
        freq: Hertz(24_000_000),
        mode: HseMode::Oscillator,
    });
    config.rcc.pll2 = Some(Pll {
        source: PllSource::HSE,
        prediv: PllPreDiv::DIV12,
        mul: PllMul::MUL240,
        divp: Some(PllDiv::DIV2),
        divq: Some(PllDiv::DIV6),
        divr: Some(PllDiv::DIV2),
    });
    config.rcc.mux.fdcansel = Fdcansel::PLL2_Q;
    let p = embassy_stm32::init(config);
    let mut can = CanConfigurator::new(p.FDCAN1, p.PD0, p.PD1, Irqs);
    let n = |v| NonZeroU8::new(v).unwrap();
    let config = can
        .config()
        .set_nominal_bit_timing(NominalBitTiming {
            prescaler: NonZeroU16::new(1).unwrap(),
            seg1: n(59),
            seg2: n(20),
            sync_jump_width: n(20),
        })
        .set_automatic_bus_off_recovery(false)
        .set_tx_buffer_mode(TxBufferMode::Fifo);
    // SAFETY: All clones wake the one static task. The vtable ignores its data pointer.
    let waker = unsafe { Waker::from_raw(raw(core::ptr::null())) };
    let cx = &mut Context::from_waker(&waker);
    // SAFETY: The host supplies this mode word before the first instruction.
    if unsafe { (0x2000_3f14 as *const u32).read_volatile() } == 1 {
        use can::{
            RxFdBuf, TxFdBuf,
            config::{DataBitTiming, FrameTransmissionConfig},
        };
        let config = config
            .set_data_bit_timing(DataBitTiming {
                transceiver_delay_compensation: false,
                prescaler: NonZeroU16::new(1).unwrap(),
                seg1: n(13),
                seg2: n(2),
                sync_jump_width: n(2),
            })
            .set_frame_transmit(FrameTransmissionConfig::AllowFdCanAndBRS);
        can.set_config(config);
        static mut FD_TX: TxFdBuf<8> = TxFdBuf::new();
        static mut FD_RX: RxFdBuf<16> = RxFdBuf::new();
        // SAFETY: Only the reset handler lends these static channels, exactly once.
        let (tx, rx) = unsafe { (&mut *(&raw mut FD_TX), &mut *(&raw mut FD_RX)) };
        let can = can.into_normal_mode().buffered_fd(tx, rx);
        let reader = can.reader();
        let mut writer = can.writer();
        let frame = wait(reader.receive(), false, cx).unwrap().unwrap().frame;
        wait(writer.write(frame), false, cx).unwrap();
        marker::<2>(0);
        // SAFETY: Keel stops here and never resumes this task.
        unsafe { asm!("bkpt #42", "udf #0", options(noreturn, nostack)) }
    }
    can.set_config(config);

    static mut TX: TxBuf<8> = TxBuf::new();
    static mut RX: RxBuf<16> = RxBuf::new();
    // SAFETY: The reset handler executes once and gives both channels exclusively to Embassy.
    let (tx, rx) = unsafe { (&mut *(&raw mut TX), &mut *(&raw mut RX)) };
    let can = can.into_normal_mode().buffered(tx, rx);
    let mut writer = can.writer();
    let reader = can.reader();
    marker::<0>(0);
    // SAFETY: The linker reserves the adjacent word for the host's scenario selector.
    let scenario = unsafe { (0x2000_3f04 as *const u32).read_volatile() };
    let receive = |i: u8, cx: &mut Context<'_>| {
        let frame = wait(reader.receive(), false, cx).unwrap().unwrap().frame;
        let expected = Frame::new_standard(0x50, &[i, 0x5a]).unwrap();
        assert_eq!(frame.id(), expected.id());
        assert_eq!(frame.data(), expected.data());
    };
    match scenario {
        0 => {
            receive(1, cx);
            receive(2, cx);
        }
        1 => {
            assert!(wait(reader.receive(), true, cx).is_none());
            let frame = |i: u8| Frame::new_standard(0x300 - u16::from(i), &[i, 0xa5]).unwrap();
            for i in 1..=11 {
                wait(writer.write(frame(i)), false, cx).unwrap();
            }
            assert!(wait(writer.write(frame(12)), true, cx).is_none());
            wait(writer.write(frame(13)), false, cx).unwrap();
            receive(1, cx);
            marker::<2>(0);
            receive(2, cx);
        }
        2 => {
            for i in 1..=16 {
                receive(i, cx);
            }
            assert!(reader.try_receive().is_err());
            receive(18, cx);
        }
        _ => panic!(),
    }
    assert!(reader.try_receive().is_err());
    // SAFETY: Keel stops at this breakpoint. Trap if execution resumes.
    unsafe { asm!("bkpt #42", "udf #0", options(noreturn, nostack)) }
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
