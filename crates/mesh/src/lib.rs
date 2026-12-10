//! Mesh veri yapıları: üçgen mesh, normaller, kenarlar ve Laplacian operatörleri.
//!
//! Birim metredir. Köşe sırası kutsaldır: bu crate'teki hiçbir fonksiyon köşeleri
//! yeniden sıralamaz, birleştirmez veya silmez. Tüm public API bu dosyadan
//! yeniden dışa aktarılır.

pub(crate) mod error;
pub(crate) mod laplacian;
pub(crate) mod mesh;
pub mod registration;
pub(crate) mod sparse;
pub mod subdivide;

/// Üç boyutlu nokta/vektör; bileşenler metre cinsindendir.
pub type Vec3 = [f64; 3];

/// İki boyutlu doku koordinatı.
pub type Vec2 = [f64; 2];

pub use error::MeshError;
pub use laplacian::{apply_laplacian, cotangent_laplacian, uniform_laplacian};
pub use mesh::TriMesh;
pub use registration::{
    CgReport, ClosestHit, ClosestPointIndex, Csr, NicpConfig, NicpLandmark, NicpResult,
    RegistrationError, nicp, rigid_align, solve_least_squares, solve_spd,
};
pub use sparse::SparseMatrix;
pub use subdivide::{Subdivision, Upsample, subdivide_region};
