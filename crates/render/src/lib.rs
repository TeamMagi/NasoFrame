//! Render: pinhole kamera modeli ve görünürlük/derinlik/silüet/normal/UV
//! haritaları. Tüm arka uçlar [`Renderer`] trait'i arkasındadır:
//! [`CpuRenderer`] her zaman, `gpu` özelliği açıksa [`GpuRenderer`] de
//! kullanılabilir. [`best_renderer`] uygun olanı seçer.
//!
//! Kamera koordinatları OpenCV kuralını izler: `+x` sağ, `+y` aşağı, `+z`
//! ileri. Birim metredir. Tüm public API bu dosyadan yeniden dışa aktarılır.

pub(crate) mod camera;
pub(crate) mod cpu;
pub(crate) mod error;
#[cfg(feature = "gpu")]
pub(crate) mod gpu;
pub(crate) mod maps;

pub use camera::{Camera, NEAR_EPS};
pub use cpu::{CpuRenderer, Renderer};
pub use error::RenderError;
#[cfg(feature = "gpu")]
pub use gpu::GpuRenderer;
pub use maps::{RenderOptions, RenderOutput};

/// Kullanılabilir en iyi render arka ucunu seçer.
///
/// `gpu` özelliği açıksa önce [`GpuRenderer`] denenir; adaptör yoksa veya
/// başlatma başarısızsa sessizce [`CpuRenderer`] döner. Özellik kapalıyken
/// her zaman CPU yolu kullanılır.
pub fn best_renderer() -> Box<dyn Renderer> {
    #[cfg(feature = "gpu")]
    if let Ok(Some(renderer)) = GpuRenderer::new() {
        return Box::new(renderer);
    }
    Box::new(CpuRenderer)
}
