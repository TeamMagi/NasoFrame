//! SAM-6 madde 13: GPU izin sınırı, sahiplik ve bekleme iptali.

use std::{
    future::Future,
    task::{Context, Waker},
    time::Duration,
};

use naso_queue::{GpuPermit, GpuSemaphore};

fn assert_send<T: Send>(_: &T) {}

#[tokio::test]
async fn capacity_is_shared_and_owned_permits_return_on_drop() {
    let gpu = GpuSemaphore::new(2);
    let clone = gpu.clone();
    assert_eq!(gpu.capacity(), 2);
    assert_eq!(gpu.available(), 2);
    let first = gpu.acquire().await;
    assert_send::<GpuPermit>(&first);
    assert_eq!(clone.available(), 1);
    let second = clone.acquire().await;
    assert_eq!(gpu.available(), 0);
    let mut waiting = Box::pin(clone.acquire());
    // Geleceği gerçekten Pending durumuna getir; zamanlamaya dayalı uyku kullanma.
    assert!(
        waiting
            .as_mut()
            .poll(&mut Context::from_waker(Waker::noop()))
            .is_pending()
    );
    drop(first);
    let third = tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .unwrap();
    assert_eq!(gpu.available(), 0);
    drop(second);
    assert_eq!(clone.available(), 1);
    drop(third);
    assert_eq!(gpu.available(), 2);
    assert_eq!(clone.capacity(), 2);
}

#[tokio::test]
async fn zero_capacity_and_default_both_provide_one_permit() {
    for gpu in [GpuSemaphore::new(0), GpuSemaphore::default()] {
        assert_eq!(gpu.capacity(), 1);
        assert_eq!(gpu.available(), 1);
        let permit = gpu.acquire().await;
        assert_eq!(gpu.available(), 0);
        drop(permit);
        assert_eq!(gpu.available(), 1);
    }
}

#[tokio::test]
async fn cancelling_pending_acquire_never_consumes_capacity() {
    // Hem izin henüz yokken hem izin bekleyene ayrıldıktan sonra gelecek bırakılır.
    for release_before_cancel in [false, true] {
        let gpu = GpuSemaphore::default();
        let held = gpu.acquire().await;
        let mut waiting = Box::pin(gpu.acquire());
        assert!(
            waiting
                .as_mut()
                .poll(&mut Context::from_waker(Waker::noop()))
                .is_pending()
        );
        assert_eq!(gpu.available(), 0);
        if release_before_cancel {
            drop(held);
            drop(waiting);
        } else {
            drop(waiting);
            assert_eq!(gpu.available(), 0);
            drop(held);
        }
        assert_eq!(gpu.available(), 1);
        let permit = tokio::time::timeout(Duration::from_secs(5), gpu.acquire())
            .await
            .unwrap();
        assert_eq!(gpu.available(), 0);
        drop(permit);
        assert_eq!(gpu.available(), 1);
    }
}
