//! Süreç içi FIFO iş kuyruğu ve yarışsız ilerleme olay yolu.
//!
//! İstemciler `JobQueue`, çalışanlar `JobWorkSource` arayüzünü kullanır.
//! `MemoryJobQueue`, `Arc` içinde paylaşılabilir; veriler yalnız bellekte saklanır.
//! Terminal olaydan sonra abonelik kapanır ve saklama sınırını aşan bitmiş işler silinir.

mod error;
mod memory;
mod traits;

pub use error::QueueError;
pub use memory::{MemoryJobQueue, QueueLimits};
pub use traits::{BoxFuture, ClaimedJob, JobQueue, JobWorkSource, Subscription};
