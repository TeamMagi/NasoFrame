//! GLB (glTF 2.0 binary) okuma/yazma.
//!
//! Tek mesh, tek primitive (`TRIANGLES`), tek node ve tek sahne yazılır/okunur.
//! POSITION, NORMAL, TEXCOORD_0 ve isteğe bağlı gömülü doku desteklenir.
//!
//! **Köşe sırası kutsaldır:** yazılan köşe `i`, `TriMesh` köşe `i`'dir. Bu crate
//! köşeleri yeniden sıralamaz, birleştirmez veya çoğaltmaz.
//!
//! Birim metredir. Harici URI'li buffer/görüntü ve `data:` URI desteklenmez;
//! yalnız GLB içine gömülü BIN verisi okunur.

pub(crate) mod error;
pub(crate) mod json;
pub(crate) mod read;
pub(crate) mod scene;
pub(crate) mod write;

pub use error::GlbError;
pub use read::{read_glb, read_glb_file};
pub use scene::{GlbScene, Texture};
pub use write::{write_glb, write_glb_file};
