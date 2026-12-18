//! Koltuk istemcisi: eşleştirme kaydı, sabitlenmiş TLS ve yerel vekil (ADR 0022).
//!
//! TLS güveni yalnız QR teklifindeki SPKI parmak izine dayanır; DNS adı veya
//! sertifika otoritesi güven kaynağı değildir. Hasta verisi diske yazılmaz.
//! Kod ve cihaz belirteci hata ayıklama çıktılarında gizlenir.
//!
//! Arayüz ana bilgisayara doğrudan değil, `127.0.0.1`'deki yerel vekile bağlanır
//! ([`SeatApp`]); vekil TLS'i sonlandırır, istekleri yeniden kurar ve cihaz
//! belirtecini yalnız kendisi ekler.

mod app;
mod client;
mod discover;
mod error;
mod mode;
mod offer;
mod page;
mod proxy;
mod record;
mod routes;
mod tls;
mod transport;
mod upstream;

pub use app::{SeatApp, SeatConfig, SeatKey, SeatStatus};
pub use client::{Me, Paired, SeatDeviceState, SeatPlatform, me, pair};
pub use discover::{DiscoverFuture, Discoverer, Found, MdnsDiscoverer, NoDiscovery};
pub use error::SeatError;
pub use mode::{AppMode, host_data_exists, read_mode, write_mode};
pub use offer::Offer;
pub use page::page_router;
pub use proxy::{Forwarder, Upstream, UpstreamError, UpstreamFuture};
pub use record::SeatRecord;
pub use transport::{Target, Timeouts, connect};
