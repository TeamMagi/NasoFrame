//! Yerel HTTP sunucusu (axum): masaüstü arayüzü ve LAN'daki diğer koltuklar.
//!
//! Gerçek işleme hattı hazırlanana dek kuyruk üzerinden çalışan sahte aşamalar ve
//! tamamen sentetik, metre birimli yüz fikstürü sunar.

mod error;
mod fake;
mod fixture;
mod routes;
mod sse;

pub use fake::{FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, PackagedOutput, fake_stages};
pub use fixture::{fixture_glb, fixture_mesh, fixture_result};
pub use routes::{API_VERSION, AppState, MAX_BODY_BYTES, router};
