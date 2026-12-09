//! GLB JSON chunk'ının serde modelleri.
//!
//! Yalnız kullandığımız alt küme modellenir; bilinmeyen alanlar okurken yok
//! sayılır. Yazarken `None` alanlar JSON'a hiç yazılmaz.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// glTF kök nesnesi.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Root {
    /// Biçim sürümü ve üretici bilgisi.
    pub asset: Asset,
    /// Varsayılan sahne indeksi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scene: Option<usize>,
    /// Sahne listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scenes: Option<Vec<SceneDef>>,
    /// Düğüm listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<Vec<NodeDef>>,
    /// Mesh listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meshes: Option<Vec<MeshDef>>,
    /// Accessor listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accessors: Option<Vec<Accessor>>,
    /// BufferView listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffer_views: Option<Vec<BufferView>>,
    /// Buffer listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffers: Option<Vec<Buffer>>,
    /// Görüntü listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<Image>>,
    /// Doku listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub textures: Option<Vec<TextureDef>>,
    /// Malzeme listesi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub materials: Option<Vec<Material>>,
}

/// `asset` nesnesi.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Asset {
    /// Biçim sürümü (yazarken `"2.0"`).
    pub version: String,
    /// Üretici adı.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generator: Option<String>,
}

/// `scenes[i]`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct SceneDef {
    /// Sahnedeki kök düğüm indeksleri.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<Vec<usize>>,
}

/// `nodes[i]`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct NodeDef {
    /// Düğüm adı.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Düğümün gösterdiği mesh indeksi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mesh: Option<usize>,
}

/// `meshes[i]`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct MeshDef {
    /// Mesh adı.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Mesh primitive'leri.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub primitives: Vec<Primitive>,
    /// Uygulamaya özel veri.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extras: Option<Value>,
}

/// `meshes[i].primitives[j]`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct Primitive {
    /// Öznitelik adı → accessor indeksi.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub attributes: BTreeMap<String, usize>,
    /// İndeks accessor'ı.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub indices: Option<usize>,
    /// Malzeme indeksi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub material: Option<usize>,
    /// Çizim modu; varsayılan 4 (`TRIANGLES`).
    #[serde(default = "default_mode")]
    pub mode: u32,
}

/// glTF varsayılan çizim modu: `TRIANGLES`.
fn default_mode() -> u32 {
    4
}

/// `accessors[i]`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Accessor {
    /// Verinin bulunduğu bufferView indeksi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffer_view: Option<usize>,
    /// BufferView içindeki bayt ofseti.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_offset: Option<usize>,
    /// Bileşen tipi (5126 = FLOAT).
    pub component_type: u32,
    /// Eleman sayısı.
    pub count: usize,
    /// glTF tipi (`VEC3`, `VEC2`, `SCALAR`, ...).
    #[serde(rename = "type")]
    pub element_type: String,
    /// Eksen bazlı en küçük değerler (POSITION için zorunlu).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<Vec<f32>>,
    /// Eksen bazlı en büyük değerler (POSITION için zorunlu).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<Vec<f32>>,
    /// Normalize edilmiş tam sayı verisi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub normalized: Option<bool>,
    /// Sparse accessor; yalnız varlığını anlamak için tutulur.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sparse: Option<Value>,
}

/// `bufferViews[i]`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BufferView {
    /// Buffer indeksi (yalnız gömülü 0 desteklenir).
    #[serde(default)]
    pub buffer: usize,
    /// Buffer içindeki bayt ofseti.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_offset: Option<usize>,
    /// Görünümün bayt uzunluğu.
    pub byte_length: usize,
    /// Elemanlar arası bayt adımı.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub byte_stride: Option<usize>,
    /// glTF hedefi (34962 = ARRAY_BUFFER, 34963 = ELEMENT_ARRAY_BUFFER).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target: Option<u32>,
}

/// `buffers[i]`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Buffer {
    /// Buffer'ın bayt uzunluğu.
    pub byte_length: usize,
    /// Harici veri adresi; hiçbir zaman yazılmaz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
}

/// `images[i]`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Image {
    /// Görüntü baytlarının bulunduğu bufferView indeksi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub buffer_view: Option<usize>,
    /// Görüntü MIME tipi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mime_type: Option<String>,
    /// Harici görüntü adresi; hiçbir zaman yazılmaz.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uri: Option<String>,
}

/// `textures[i]`.
#[derive(Debug, Serialize, Deserialize)]
pub(crate) struct TextureDef {
    /// Görüntü indeksi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<usize>,
    /// Örnekleyici indeksi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampler: Option<usize>,
}

/// `materials[i]`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Material {
    /// PBR metalik-pürüzlülük parametreleri.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pbr_metallic_roughness: Option<PbrMetallicRoughness>,
}

/// `materials[i].pbrMetallicRoughness`.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PbrMetallicRoughness {
    /// Taban renk dokusu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_color_texture: Option<TextureInfo>,
    /// Metalik faktör.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metallic_factor: Option<f32>,
    /// Pürüzlülük faktörü.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub roughness_factor: Option<f32>,
}

/// Doku referansı.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TextureInfo {
    /// Doku indeksi.
    pub index: usize,
    /// Kullanılacak UV seti.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tex_coord: Option<u32>,
}
