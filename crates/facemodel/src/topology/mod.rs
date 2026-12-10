//! Topoloji sözleşmesi: eksen kuralı, bölgeler, UV üretimi ve dosya biçimi.
//!
//! Bu modül, FLAME 2023 Open şablonu üzerindeki **köşe sırası kutsal** kuralını
//! ve SER-2 veri sözleşmesini uygular. Gerçek model dosyası henüz repoda
//! olmadığı için tüm geliştirme ve testler
//! [`synthetic::tiny_model`](crate::synthetic::tiny_model) ile yapılır; gerçek
//! model gelince aynı araçlar dosyayı üretir.
//!
//! Alt modüller:
//! - [`anatomy`]: orta sagital profilden anatomik noktalar.
//! - [`axes`]: eksen kuralı (+Y yukarı, +Z ileri, +X kişinin solu, metre).
//! - [`regions`]: `nose`, `lips`, `left_eye`, `right_eye`, `scalp`, `face`,
//!   `neck` bölge kümeleri ve geometriden ilk taslak.
//! - [`uv`]: silindirik UV üretimi ve arka dikiş bölme.
//! - [`file`]: `schema_version: 1` JSON sözleşme dosyası.

pub mod anatomy;
pub mod axes;
pub mod error;
pub mod file;
pub mod regions;
pub mod uv;

pub use anatomy::{Anatomy, detect_anatomy};
pub use axes::check_axes;
pub use error::TopologyError;
pub use file::{ReferenceVertices, TopologyFile, template_hash};
pub use regions::{REGION_NAMES, RegionRule, RegionSpec, Regions, regions_from_geometry};
pub use uv::{SeamSplit, cylindrical_uv_split};
