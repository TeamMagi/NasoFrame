//! Telefon eşleştirme (bir kerelik QR, sabitlenmiş anahtarlı TLS) ve klinik Wi-Fi üzerinden foto/video alımı.
//!
//! Protokol `docs/adr/0015-telefon-baglantisi.md` belgesindedir. [`LinkService`] masaüstünün
//! kullandığı arayüzdür; yalnız açık bir eşleştirme ya da kayıtlı cihaz varken TLS 1.3
//! dinleyicisi açar ve şifreli depoda devam ettirilebilir yüklemeleri yönetir.

mod devices;
mod discovery;
mod error;
mod identity;
mod pairing;
mod routes;
mod seat;
mod secret;
mod server;
mod service;
mod transfer;
mod uploads;

pub use devices::DeviceInfo;
pub use error::LinkError;
pub use naso_store::{DeviceKind, DevicePlatform, DeviceState};
pub use pairing::PairingTicket;
pub use routes::ActiveDevice;
pub use seat::{SeatDevice, SessionGate, SessionVerdict};
pub use server::is_local_peer;
pub use service::{Clock, LinkConfig, LinkService, SystemClock, UploadBinding};
pub use uploads::UploadInfo;
