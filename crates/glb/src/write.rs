//! GLB yazma.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::GlbError;
use crate::json::{
    Accessor, Asset, Buffer, BufferView, Image, Material, MeshDef, NodeDef, PbrMetallicRoughness,
    Primitive, Root, SceneDef, TextureDef, TextureInfo,
};
use crate::scene::GlbScene;

/// GLB sihirli sayısı: `"glTF"`.
const GLB_MAGIC: u32 = 0x4654_6C67;
/// GLB sürüm numarası.
const GLB_VERSION: u32 = 2;
/// JSON chunk tipi (`"JSON"`).
const CHUNK_JSON: u32 = 0x4E4F_534A;
/// BIN chunk tipi (`"BIN\0"`).
const CHUNK_BIN: u32 = 0x004E_4942;
/// glTF `ARRAY_BUFFER` hedefi.
const TARGET_ARRAY_BUFFER: u32 = 34962;
/// glTF `ELEMENT_ARRAY_BUFFER` hedefi.
const TARGET_ELEMENT_ARRAY_BUFFER: u32 = 34963;
/// glTF `FLOAT` bileşen tipi.
const COMPONENT_FLOAT: u32 = 5126;
/// glTF `UNSIGNED_INT` bileşen tipi.
const COMPONENT_UNSIGNED_INT: u32 = 5125;
/// `TRIANGLES` çizim modu.
const MODE_TRIANGLES: u32 = 4;

/// Sahneyi GLB baytlarına yazar.
///
/// Tek mesh, tek primitive (`TRIANGLES`), tek node ve tek sahne üretir.
/// Köşe sırası korunur: yazılan köşe `i`, `scene.mesh` köşe `i`'dir. POSITION
/// accessor'ına zorunlu `min`/`max` yazılır.
///
/// TriMesh UV değerleri `(u, v)` olduğu gibi `TEXCOORD_0`'a yazılır; glTF'in
/// "v ekseni yukarıdan aşağı" kuralı için dönüşüm yapılmaz.
///
/// `texture` varsa `TEXCOORD_0` da zorunludur; yoksa [`GlbError::TextureWithoutUvs`]
/// döner.
pub fn write_glb(scene: &GlbScene) -> Result<Vec<u8>, GlbError> {
    scene.mesh.validate()?;

    if scene.texture.is_some() && scene.mesh.uvs.is_none() {
        return Err(GlbError::TextureWithoutUvs);
    }
    if let Some(texture) = &scene.texture {
        if texture.bytes.is_empty() {
            return Err(GlbError::EmptyTexture);
        }
        if texture.mime_type.trim().is_empty() {
            return Err(GlbError::MissingMimeType);
        }
    }

    let mesh = &scene.mesh;
    let mut binary = BinBuilder::default();
    let mut accessors: Vec<Accessor> = Vec::new();
    let mut attributes: BTreeMap<String, usize> = BTreeMap::new();

    if !mesh.positions.is_empty() {
        let mut positions = Vec::with_capacity(mesh.positions.len() * 3);
        for (vertex, position) in mesh.positions.iter().enumerate() {
            for &coordinate in position {
                let value = coordinate as f32;
                if !value.is_finite() {
                    return Err(GlbError::CoordinateOutOfRange { vertex });
                }
                positions.push(value);
            }
        }

        let (min, max) = bounds(&positions);
        let view = binary.add(&floats_to_le_bytes(&positions), Some(TARGET_ARRAY_BUFFER));
        let index = accessors.len();
        accessors.push(Accessor {
            buffer_view: Some(view),
            byte_offset: None,
            component_type: COMPONENT_FLOAT,
            count: mesh.positions.len(),
            element_type: "VEC3".to_string(),
            min: Some(min),
            max: Some(max),
            normalized: None,
            sparse: None,
        });
        attributes.insert("POSITION".to_string(), index);

        if let Some(normals) = &mesh.normals {
            let mut values = Vec::with_capacity(normals.len() * 3);
            for normal in normals {
                for &coordinate in normal {
                    let value = coordinate as f32;
                    if !value.is_finite() {
                        return Err(GlbError::CoordinateOutOfRange {
                            vertex: values.len() / 3,
                        });
                    }
                    values.push(value);
                }
            }
            let view = binary.add(&floats_to_le_bytes(&values), Some(TARGET_ARRAY_BUFFER));
            let index = accessors.len();
            accessors.push(Accessor {
                buffer_view: Some(view),
                byte_offset: None,
                component_type: COMPONENT_FLOAT,
                count: normals.len(),
                element_type: "VEC3".to_string(),
                min: None,
                max: None,
                normalized: None,
                sparse: None,
            });
            attributes.insert("NORMAL".to_string(), index);
        }

        if let Some(uvs) = &mesh.uvs {
            let mut values = Vec::with_capacity(uvs.len() * 2);
            for uv in uvs {
                for &coordinate in uv {
                    let value = coordinate as f32;
                    if !value.is_finite() {
                        return Err(GlbError::CoordinateOutOfRange {
                            vertex: values.len() / 2,
                        });
                    }
                    values.push(value);
                }
            }
            let view = binary.add(&floats_to_le_bytes(&values), Some(TARGET_ARRAY_BUFFER));
            let index = accessors.len();
            accessors.push(Accessor {
                buffer_view: Some(view),
                byte_offset: None,
                component_type: COMPONENT_FLOAT,
                count: uvs.len(),
                element_type: "VEC2".to_string(),
                min: None,
                max: None,
                normalized: None,
                sparse: None,
            });
            attributes.insert("TEXCOORD_0".to_string(), index);
        }
    }

    let mut indices_accessor = None;
    if !mesh.faces.is_empty() {
        let mut indices = Vec::with_capacity(mesh.faces.len() * 3);
        for &[a, b, c] in &mesh.faces {
            indices.extend_from_slice(&[a, b, c]);
        }
        let mut index_bytes = Vec::with_capacity(indices.len() * size_of::<u32>());
        for index in &indices {
            index_bytes.extend_from_slice(&index.to_le_bytes());
        }
        let view = binary.add(&index_bytes, Some(TARGET_ELEMENT_ARRAY_BUFFER));
        let index = accessors.len();
        accessors.push(Accessor {
            buffer_view: Some(view),
            byte_offset: None,
            component_type: COMPONENT_UNSIGNED_INT,
            count: indices.len(),
            element_type: "SCALAR".to_string(),
            min: None,
            max: None,
            normalized: None,
            sparse: None,
        });
        indices_accessor = Some(index);
    }

    let (images, textures, materials, material_index) = if let Some(texture) = &scene.texture {
        let view = binary.add(&texture.bytes, None);
        (
            Some(vec![Image {
                buffer_view: Some(view),
                mime_type: Some(texture.mime_type.clone()),
                uri: None,
            }]),
            Some(vec![TextureDef {
                source: Some(0),
                sampler: None,
            }]),
            Some(vec![Material {
                pbr_metallic_roughness: Some(PbrMetallicRoughness {
                    base_color_texture: Some(TextureInfo {
                        index: 0,
                        tex_coord: Some(0),
                    }),
                    metallic_factor: Some(0.0),
                    roughness_factor: Some(1.0),
                }),
            }]),
            Some(0_usize),
        )
    } else {
        (None, None, None, None)
    };

    let primitive = Primitive {
        attributes,
        indices: indices_accessor,
        material: material_index,
        mode: MODE_TRIANGLES,
    };

    let buffer_views = if binary.views.is_empty() {
        None
    } else {
        Some(binary.views)
    };
    let buffers = if binary.bytes.is_empty() {
        None
    } else {
        Some(vec![Buffer {
            byte_length: binary.bytes.len(),
            uri: None,
        }])
    };

    let root = Root {
        asset: Asset {
            version: "2.0".to_string(),
            generator: Some("NasoFrame naso-glb".to_string()),
        },
        scene: Some(0),
        scenes: Some(vec![SceneDef {
            nodes: Some(vec![0]),
        }]),
        nodes: Some(vec![NodeDef {
            name: scene.name.clone(),
            mesh: Some(0),
        }]),
        meshes: Some(vec![MeshDef {
            name: scene.name.clone(),
            primitives: vec![primitive],
            extras: scene.extras.clone(),
        }]),
        accessors: if accessors.is_empty() {
            None
        } else {
            Some(accessors)
        },
        buffer_views,
        buffers,
        images,
        textures,
        materials,
    };

    pack(root, binary.bytes)
}

/// JSON ve BIN chunk'larını GLB kabına paketler.
fn pack(root: Root, binary: Vec<u8>) -> Result<Vec<u8>, GlbError> {
    let mut json_chunk = serde_json::to_vec(&root)?;
    while !json_chunk.len().is_multiple_of(4) {
        json_chunk.push(b' ');
    }

    let mut binary_chunk = binary;
    while !binary_chunk.len().is_multiple_of(4) {
        binary_chunk.push(0);
    }

    let binary_total = if binary_chunk.is_empty() {
        0
    } else {
        8 + binary_chunk.len()
    };
    let total = 12 + 8 + json_chunk.len() + binary_total;
    let total_u32 = u32::try_from(total).map_err(|_| GlbError::FileTooLarge { len: total })?;
    let json_u32 = u32::try_from(json_chunk.len()).map_err(|_| GlbError::FileTooLarge {
        len: json_chunk.len(),
    })?;

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&GLB_MAGIC.to_le_bytes());
    out.extend_from_slice(&GLB_VERSION.to_le_bytes());
    out.extend_from_slice(&total_u32.to_le_bytes());
    out.extend_from_slice(&json_u32.to_le_bytes());
    out.extend_from_slice(&CHUNK_JSON.to_le_bytes());
    out.extend_from_slice(&json_chunk);

    if !binary_chunk.is_empty() {
        let binary_u32 = u32::try_from(binary_chunk.len()).map_err(|_| GlbError::FileTooLarge {
            len: binary_chunk.len(),
        })?;
        out.extend_from_slice(&binary_u32.to_le_bytes());
        out.extend_from_slice(&CHUNK_BIN.to_le_bytes());
        out.extend_from_slice(&binary_chunk);
    }

    Ok(out)
}

/// BIN chunk'ını ve bufferView listesini büyüten yardımcı.
#[derive(Debug, Default)]
struct BinBuilder {
    /// Birikmiş BIN verisi.
    bytes: Vec<u8>,
    /// Şimdiye kadar eklenen bufferView'lar.
    views: Vec<BufferView>,
}

impl BinBuilder {
    /// Veriyi 4 bayta hizalayarak ekler ve bufferView indeksini döner.
    fn add(&mut self, data: &[u8], target: Option<u32>) -> usize {
        while !self.bytes.len().is_multiple_of(4) {
            self.bytes.push(0);
        }
        let byte_offset = self.bytes.len();
        self.bytes.extend_from_slice(data);
        self.views.push(BufferView {
            buffer: 0,
            byte_offset: Some(byte_offset),
            byte_length: data.len(),
            byte_stride: None,
            target,
        });
        self.views.len() - 1
    }
}

/// `f32` dilimini little-endian baytlara çevirir.
fn floats_to_le_bytes(values: &[f32]) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(std::mem::size_of_val(values));
    for value in values {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    bytes
}

/// VEC3 değerleri için eksen bazlı `(min, max)` hesaplar.
fn bounds(values: &[f32]) -> (Vec<f32>, Vec<f32>) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for vertex in values.as_chunks::<3>().0 {
        for axis in 0..3 {
            min[axis] = min[axis].min(vertex[axis]);
            max[axis] = max[axis].max(vertex[axis]);
        }
    }
    (min.to_vec(), max.to_vec())
}

/// Sahneyi GLB dosyasına yazar.
///
/// [`write_glb`] ile aynı biçimi üretir; dosya [`std::fs::write`] ile yazılır.
pub fn write_glb_file(path: &Path, scene: &GlbScene) -> Result<(), GlbError> {
    let bytes = write_glb(scene)?;
    std::fs::write(path, bytes)?;
    Ok(())
}
