//! GLB sahne tipleri.

use naso_mesh::TriMesh;

/// GLB içine gömülecek doku (görüntü) verisi.
///
/// `mime_type` glTF `image.mimeType` alanına yazılır; beklenen değerler
/// `"image/png"` veya `"image/jpeg"`'dir. `bytes` ham görüntü baytlarıdır,
/// GLB'nin BIN chunk'ına olduğu gibi gömülür.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Texture {
    /// Görüntünün MIME tipi (`"image/png"` veya `"image/jpeg"`).
    pub mime_type: String,
    /// Ham görüntü baytları.
    pub bytes: Vec<u8>,
}

/// Tek mesh'li GLB sahnesi.
///
/// Yazarken tek mesh, tek primitive (`TRIANGLES`), tek node ve tek sahne
/// üretilir. `name`, hem mesh hem node adı olarak yazılır; `extras` yalnız
/// `mesh.extras` alanına yazılır.
#[derive(Debug, Clone)]
pub struct GlbScene {
    /// Yazılacak/okunan mesh. Köşe sırası korunur.
    pub mesh: TriMesh,
    /// İsteğe bağlı gömülü doku.
    pub texture: Option<Texture>,
    /// İsteğe bağlı mesh/node adı.
    pub name: Option<String>,
    /// İsteğe bağlı `mesh.extras` JSON değeri.
    pub extras: Option<serde_json::Value>,
}
