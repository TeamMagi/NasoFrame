//! Yerel HTTP sunucusu (axum): masaüstü arayüzü ve LAN'daki diğer koltuklar.
//!
//! Gerçek işleme hattı hazırlanana dek kuyruk üzerinden çalışan sahte aşamalar ve
//! tamamen sentetik, metre birimli yüz fikstürü sunar.

mod fake;
mod fixture;

pub use fake::{FAKE_NO_FACE_FILE_ID, FakeConfig, FakeRunner, PackagedOutput, fake_stages};
pub use fixture::{fixture_glb, fixture_mesh, fixture_result};
