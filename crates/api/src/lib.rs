//! Loopback HTTP API: Host/Origin güvenliği, CORS ve güvenli erişim günlüğü.
//!
//! Gerçek işleme hattı hazırlanana dek kuyruk üzerinden çalışan sahte aşamalar ve
//! tamamen sentetik, metre birimli yüz fikstürü ve geliştirme sunucusu yardımcıları sunar.
//!
//! İsteğe bağlı oturum belirteciyle Bearer kimlik doğrulaması sağlar.

mod auth;
mod error;
mod fake;
mod fixture;
mod routes;
mod security;
mod server;
mod sse;

pub use auth::{SessionToken, TokenError};
pub use fake::{FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, fake_stages};
pub use fixture::{fixture_glb, fixture_mesh, fixture_result};
pub use naso_contracts::PackagedOutput;
pub use routes::{API_VERSION, AppState, MAX_BODY_BYTES, router};
pub use security::{DEFAULT_ALLOWED_ORIGINS, SecurityError, SecurityPolicy, is_host_allowed};
pub use server::{AddrError, DEFAULT_ADDR, bind, parse_listen_addr, serve};
