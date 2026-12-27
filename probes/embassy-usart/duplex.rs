//! Split USART3 on a single task. Scenario numbers correspond to Schedule in driver.rs.
use super::{READY, marker, wait};
use core::pin::pin;
use core::sync::atomic::Ordering;
use core::task::{Context, Poll, Waker};
use embassy_stm32::mode::Async;
use embassy_stm32::usart::{UartRx, UartTx};

pub(super) fn overlap(
    scenario: u8,
    tx: &mut UartTx<'_, Async>,
    rx: &mut UartRx<'_, Async>,
    first: &mut [u8; 4],
    cx: &mut Context<'_>,
) {
    tx.blocking_write(&[0x56, 0xa7]).unwrap();
    READY.store(false, Ordering::Relaxed);
    match scenario {
        0 | 1 | 4 | 5 => {
            let fixed = scenario >= 4;
            let rx_first = matches!(scenario, 0 | 4);
            let mut read = pin!(async {
                if fixed {
                    rx.read(first).await.map(|()| first.len())
                } else {
                    rx.read_until_idle(first).await
                }
            });
            let mut flush = pin!(tx.flush());
            assert!(read.as_mut().poll(cx).is_pending());
            assert!(flush.as_mut().poll(cx).is_pending());
            marker::<3>(0);
            assert!(READY.swap(false, Ordering::Acquire));
            marker::<7>(0);
            if !rx_first {
                assert!(matches!(flush.as_mut().poll(cx), Poll::Ready(Ok(()))));
            }
            if fixed {
                assert!(read.as_mut().poll(cx).is_pending());
            } else {
                assert!(matches!(read.as_mut().poll(cx), Poll::Ready(Ok(1))));
            }
            marker::<8>(0);
            if rx_first {
                loop {
                    match flush.as_mut().poll(cx) {
                        Poll::Ready(result) => break result.unwrap(),
                        Poll::Pending if READY.swap(false, Ordering::Acquire) => {}
                        Poll::Pending => {
                            marker::<99>(1);
                            panic!();
                        }
                    }
                }
            }
            if fixed {
                marker::<9>(0);
                assert!(READY.swap(false, Ordering::Acquire));
                assert!(matches!(read.as_mut().poll(cx), Poll::Ready(Ok(4))));
            }
        }
        2 => {
            let mut flush = pin!(tx.flush());
            assert!(flush.as_mut().poll(cx).is_pending());
            {
                let mut read = pin!(rx.read_until_idle(first));
                assert!(read.as_mut().poll(cx).is_pending());
                marker::<3>(0);
            }
            marker::<4>(0);
            assert!(READY.swap(false, Ordering::Acquire));
            assert!(matches!(flush.as_mut().poll(cx), Poll::Ready(Ok(()))));
        }
        3 | 6 => {
            let mut read = pin!(rx.read_until_idle(first));
            // Isolate the cancelled flush's waker from the shared USART interrupt.
            let mut noop = Context::from_waker(Waker::noop());
            assert!(
                read.as_mut()
                    .poll(if scenario == 6 { &mut noop } else { cx })
                    .is_pending()
            );
            {
                let mut flush = pin!(tx.flush());
                assert!(flush.as_mut().poll(cx).is_pending());
                marker::<3>(0);
            }
            marker::<4>(0);
            if scenario == 6 {
                assert!(READY.swap(false, Ordering::Acquire));
            }
            wait(tx.flush(), false, cx).unwrap().unwrap();
            marker::<5>(0);
            assert!(matches!(read.as_mut().poll(cx), Poll::Ready(Ok(4))));
        }
        _ => panic!(),
    }
    marker::<6>(0);
}
