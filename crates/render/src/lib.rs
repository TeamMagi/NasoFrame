//! Render: pinhole kamera modeli ve görünürlük/derinlik/silüet/normal/UV
//! haritaları. wgpu yolu ileride gelecektir; tüm arka uçlar [`Renderer`] trait'i
//! arkasındadır ve [`CpuRenderer`] ilk uygulamadır.
//!
//! Kamera koordinatları OpenCV kuralını izler: `+x` sağ, `+y` aşağı, `+z`
//! ileri. Birim metredir. Tüm public API bu dosyadan yeniden dışa aktarılır.

pub(crate) mod camera;
pub(crate) mod cpu;
pub(crate) mod error;
pub(crate) mod maps;

pub use camera::{Camera, NEAR_EPS};
pub use cpu::{CpuRenderer, Renderer};
pub use error::RenderError;
pub use maps::{RenderOptions, RenderOutput};
