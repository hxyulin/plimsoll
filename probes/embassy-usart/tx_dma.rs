//! Two DMA streams on a single interrupt-driven task.
use super::{READY, marker, wait};
use core::pin::pin;
use core::sync::atomic::Ordering;
use core::task::{Context, Poll};
use embassy_stm32::mode::Async;
use embassy_stm32::usart::{UartRx, UartTx};

pub(super) fn overlap(
    scenario: u8,
    tx: &mut UartTx<'_, Async>,
    rx: &mut UartRx<'_, Async>,
    first: &mut [u8; 4],
    source: &mut [u8; 4],
    cx: &mut Context<'_>,
) {
    let fixed = scenario & 1 != 0;
    let order = scenario >> 1;
    let mut read = pin!(async {
        if fixed {
            rx.read(first).await.map(|()| first.len())
        } else {
            rx.read_until_idle(first).await
        }
    });
    assert!(read.as_mut().poll(cx).is_pending());
    *source = [0x56, 0xa7, 0x21, 0x83];
    {
        let mut write = pin!(tx.write(source));
        assert!(write.as_mut().poll(cx).is_pending());
        marker::<10>(0);
        if order != 3 {
            assert!(READY.swap(false, Ordering::Acquire));
            if order == 0 || order == 2 {
                let n = if fixed || order == 2 { 4 } else { 2 };
                assert_eq!(read.as_mut().poll(cx), Poll::Ready(Ok(n)));
            }
            if order == 0 {
                marker::<11>(0);
                assert!(READY.swap(false, Ordering::Acquire));
            }
            assert!(matches!(write.as_mut().poll(cx), Poll::Ready(Ok(()))));
        }
    }
    if order == 3 {
        marker::<12>(0);
        *source = [0x8d, 0x12, 0x34, 0x96];
        wait(tx.write(source), false, cx).unwrap().unwrap();
    }
    wait(tx.flush(), false, cx).unwrap().unwrap();
    if order == 1 || order == 3 {
        marker::<13>(0);
        assert!(READY.swap(false, Ordering::Acquire));
        assert_eq!(
            read.as_mut().poll(cx),
            Poll::Ready(Ok(if fixed { 4 } else { 2 }))
        );
    }
}
