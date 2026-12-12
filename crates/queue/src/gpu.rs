use std::sync::Arc;

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Kopyaları aynı GPU eşzamanlılık sınırını paylaşan semafor.
#[derive(Debug, Clone)]
pub struct GpuSemaphore {
    semaphore: Arc<Semaphore>,
    capacity: usize,
}

impl GpuSemaphore {
    /// Kapasiteyi en az bir, Tokio'nun desteklediği üst sınıra kadar kabul eder.
    pub fn new(capacity: usize) -> Self {
        let capacity = capacity.clamp(1, Semaphore::MAX_PERMITS);
        Self {
            semaphore: Arc::new(Semaphore::new(capacity)),
            capacity,
        }
    }

    /// Toplam izin sayısını getirir.
    pub fn capacity(&self) -> usize {
        self.capacity
    }

    /// Şu anda kullanılabilir izin sayısını getirir.
    pub fn available(&self) -> usize {
        self.semaphore.available_permits()
    }

    /// Sahipli izin bekler; bekleyen gelecek bırakılırsa kapasite tüketilmez.
    pub async fn acquire(&self) -> GpuPermit {
        match Arc::clone(&self.semaphore).acquire_owned().await {
            Ok(permit) => GpuPermit { _permit: permit },
            // Semafor dışarı açılmadığından kapatılamaz; bu kol erişilemez.
            Err(_) => std::future::pending().await,
        }
    }
}

impl Default for GpuSemaphore {
    fn default() -> Self {
        Self::new(1)
    }
}

/// Bırakıldığında GPU kapasitesini geri veren, iş parçacıkları arasında taşınabilen izin.
#[derive(Debug)]
pub struct GpuPermit {
    _permit: OwnedSemaphorePermit,
}
