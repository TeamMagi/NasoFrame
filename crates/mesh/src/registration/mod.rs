//! Mesh kaydı: en yakın nokta BVH'si, seyrek çözücü ve non-rigid ICP.
//!
//! Yöntem: Amberg, Romdhani, Vetter 2007, "Optimal Step Nonrigid ICP Algorithms
//! for Surface Registration". Köşe sırası kutsaldır: kayıt sonucu şablon köşe
//! sırasıyla döner.

mod bvh;
mod nicp;
mod solver;

pub use bvh::{ClosestHit, ClosestPointIndex};
pub use nicp::{
    NicpConfig, NicpLandmark, NicpResult, NicpStats, RegistrationError, nicp, nicp_with_stats,
    rigid_align,
};
pub use solver::{CgReport, Csr, solve_least_squares, solve_spd};
