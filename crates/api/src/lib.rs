//! Loopback HTTP API: Host/Origin güvenliği, CORS ve güvenli erişim günlüğü.
//!
//! Gerçek işleme hattı hazırlanana dek kuyruk üzerinden çalışan sahte aşamalar ve
//! tamamen sentetik, metre birimli yüz fikstürü ve geliştirme sunucusu yardımcıları sunar.
//!
//! İsteğe bağlı oturum belirteciyle Bearer kimlik doğrulaması sağlar. Kimlik servisi
//! verilirse kullanıcı, rol ve 2FA uçları da açılır ([`AppState::with_auth`], ADR 0016).

mod access;
mod accounts;
mod auth;
mod clinic;
mod error;
mod fake;
mod fixture;
pub mod license;
mod link;
mod routes;
mod seat;
mod security;
mod server;
mod shell;
mod sse;

pub use access::SESSION_HEADER;
pub use accounts::MAX_AUTH_BODY_BYTES;
pub use auth::{SessionToken, TokenError};
pub use fake::{FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, fake_stages};
pub use fixture::{fixture_glb, fixture_mesh, fixture_result};
pub use license::{LicenseControl, LicenseHandle};
pub use naso_contracts::PackagedOutput;
pub use routes::{API_VERSION, AppState, MAX_BODY_BYTES, SEAT_PROTOCOL, router};
pub use seat::{SeatSurfaceError, seat_router};
pub use security::{DEFAULT_ALLOWED_ORIGINS, SecurityError, SecurityPolicy, is_host_allowed};
pub use server::{AddrError, DEFAULT_ADDR, bind, parse_listen_addr, serve};
pub use shell::{guard_local, protect_local, serve_router};
