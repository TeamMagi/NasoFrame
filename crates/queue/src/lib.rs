//! Süreç içi FIFO iş kuyruğu ve yarışsız ilerleme olay yolu.
//!
//! İstemciler `JobQueue`, çalışanlar `JobWorkSource` arayüzünü kullanır.
//! `SqliteJobQueue` kalıcıdır. `MemoryJobQueue` verileri sınırlı bir bellek deposunda tutar.
//! Terminal olaydan sonra abonelik kapanır.

mod error;
mod gpu;
mod memory;
mod sqlite;
mod traits;
mod transition;

pub use error::QueueError;
pub use gpu::{GpuPermit, GpuSemaphore};
pub use memory::{MemoryJobQueue, QueueLimits};
pub use sqlite::SqliteJobQueue;
pub use traits::{BoxFuture, ClaimedJob, JobQueue, JobWorkSource, Subscription};
