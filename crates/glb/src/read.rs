//! GLB okuma.

use std::path::Path;

use naso_mesh::TriMesh;

use crate::error::GlbError;
use crate::json::{Primitive, Root};
use crate::scene::{GlbScene, Texture};

/// GLB sihirli sayısı: `"glTF"`.
const GLB_MAGIC: u32 = 0x4654_6C67;
/// Desteklenen GLB sürümü.
const GLB_VERSION: u32 = 2;
/// JSON chunk tipi (`"JSON"`).
const CHUNK_JSON: u32 = 0x4E4F_534A;
/// BIN chunk tipi (`"BIN\0"`).
const CHUNK_BIN: u32 = 0x004E_4942;
/// glTF `FLOAT` bileşen tipi.
const COMPONENT_FLOAT: u32 = 5126;
/// glTF `UNSIGNED_BYTE` bileşen tipi.
const COMPONENT_UNSIGNED_BYTE: u32 = 5121;
/// glTF `UNSIGNED_SHORT` bileşen tipi.
const COMPONENT_UNSIGNED_SHORT: u32 = 5123;
/// glTF `UNSIGNED_INT` bileşen tipi.
const COMPONENT_UNSIGNED_INT: u32 = 5125;
/// `TRIANGLES` çizim modu.
const MODE_TRIANGLES: u32 = 4;

/// GLB baytlarını okuyup tek mesh'li sahneye çevirir.
///
/// Başlık, chunk tipleri/uzunlukları ve tüm dilim sınırları doğrulanır; bozuk
/// veya kısa veride panic yerine [`GlbError`] döner.
///
/// İlk mesh'in ilk primitive'i okunur. İndeks yoksa köşeler sıralı üçgen
/// olarak yorumlanır: `(0,1,2)`, `(3,4,5)`, ... Harici URI'li buffer/görüntü
/// ve `data:` URI kabul edilmez. Okunan mesh [`TriMesh::validate`] ile
/// doğrulanır.
///
/// `TEXCOORD_0` değerleri glTF'teki gibi `(u, v)` olarak okunur; dönüşüm
/// yapılmaz.
pub fn read_glb(bytes: &[u8]) -> Result<GlbScene, GlbError> {
    let chunks = split_chunks(bytes)?;
    let root: Root = serde_json::from_slice(chunks.json)?;

    let major = root.asset.version.split('.').next().unwrap_or_default();
    if major != "2" {
        return Err(GlbError::UnsupportedAssetVersion {
            found: root.asset.version.clone(),
        });
    }

    check_buffers(&root, chunks.binary)?;

    let mesh_def = root
        .meshes
        .as_ref()
        .and_then(|meshes| meshes.first())
        .ok_or(GlbError::NoMesh)?;
    let primitive = mesh_def.primitives.first().ok_or(GlbError::NoPrimitive)?;

    if primitive.mode != MODE_TRIANGLES {
        return Err(GlbError::UnsupportedMode {
            found: primitive.mode,
        });
    }

    let mut normals = None;
    let mut uvs = None;

    let positions = if let Some(&index) = primitive.attributes.get("POSITION") {
        let accessor = accessor_data(&root, chunks.binary, index, "POSITION")?;
        require_components(&accessor, "POSITION", "VEC3", 3)?;
        let values = read_f32_values(&accessor, "POSITION")?;
        values
            .as_chunks::<3>()
            .0
            .iter()
            .map(|value| {
                [
                    f64::from(value[0]),
                    f64::from(value[1]),
                    f64::from(value[2]),
                ]
            })
            .collect::<Vec<[f64; 3]>>()
    } else if primitive.attributes.is_empty() {
        Vec::new()
    } else {
        return Err(GlbError::MissingAttribute { name: "POSITION" });
    };

    if let Some(&index) = primitive.attributes.get("NORMAL") {
        let accessor = accessor_data(&root, chunks.binary, index, "NORMAL")?;
        require_components(&accessor, "NORMAL", "VEC3", 3)?;
        let values = read_f32_values(&accessor, "NORMAL")?;
        normals = Some(
            values
                .as_chunks::<3>()
                .0
                .iter()
                .map(|value| {
                    [
                        f64::from(value[0]),
                        f64::from(value[1]),
                        f64::from(value[2]),
                    ]
                })
                .collect::<Vec<[f64; 3]>>(),
        );
    }

    if let Some(&index) = primitive.attributes.get("TEXCOORD_0") {
        let accessor = accessor_data(&root, chunks.binary, index, "TEXCOORD_0")?;
        require_components(&accessor, "TEXCOORD_0", "VEC2", 2)?;
        let values = read_f32_values(&accessor, "TEXCOORD_0")?;
        uvs = Some(
            values
                .as_chunks::<2>()
                .0
                .iter()
                .map(|value| [f64::from(value[0]), f64::from(value[1])])
                .collect::<Vec<[f64; 2]>>(),
        );
    }

    let faces = if let Some(index) = primitive.indices {
        let accessor = accessor_data(&root, chunks.binary, index, "indeksler")?;
        if accessor.components != 1 {
            return Err(GlbError::IndexNotScalar {
                found: accessor.element_type.clone(),
            });
        }
        let indices = read_indices(&accessor)?;
        if indices.len() % 3 != 0 {
            return Err(GlbError::InvalidIndexCount {
                count: indices.len(),
            });
        }
        indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|triangle| [triangle[0], triangle[1], triangle[2]])
            .collect::<Vec<[u32; 3]>>()
    } else {
        if positions.len() % 3 != 0 {
            return Err(GlbError::InvalidVertexCount {
                count: positions.len(),
            });
        }
        (0..positions.len() / 3)
            .map(|triangle| {
                let base = triangle as u32 * 3;
                [base, base + 1, base + 2]
            })
            .collect::<Vec<[u32; 3]>>()
    };

    let texture = read_texture(&root, chunks.binary, primitive)?;

    let mesh = TriMesh {
        positions,
        faces,
        uvs,
        normals,
    };
    mesh.validate()?;

    let name = mesh_def.name.clone().or_else(|| {
        root.nodes
            .as_ref()
            .and_then(|nodes| nodes.first())
            .and_then(|node| node.name.clone())
    });

    Ok(GlbScene {
        mesh,
        texture,
        name,
        extras: mesh_def.extras.clone(),
    })
}

/// GLB dosyasını okuyup sahneye çevirir.
///
/// [`read_glb`] ile aynı doğrulamayı yapar; dosya [`std::fs::read`] ile okunur.
pub fn read_glb_file(path: &Path) -> Result<GlbScene, GlbError> {
    let bytes = std::fs::read(path)?;
    read_glb(&bytes)
}

/// GLB kabındaki JSON ve BIN chunk'ları.
struct Chunks<'a> {
    /// JSON chunk içeriği (sondaki boşluk dolgusu dahil).
    json: &'a [u8],
    /// BIN chunk içeriği; yoksa boş dilim.
    binary: &'a [u8],
}

/// Başlığı ve chunk'ları doğrulayıp ayırır.
fn split_chunks(bytes: &[u8]) -> Result<Chunks<'_>, GlbError> {
    if bytes.len() < 12 {
        return Err(GlbError::TooShort { len: bytes.len() });
    }

    let magic = u32_at(bytes, 0).ok_or(GlbError::TooShort { len: bytes.len() })?;
    if magic != GLB_MAGIC {
        return Err(GlbError::BadMagic { found: magic });
    }

    let version = u32_at(bytes, 4).ok_or(GlbError::TooShort { len: bytes.len() })?;
    if version != GLB_VERSION {
        return Err(GlbError::UnsupportedVersion { found: version });
    }

    let declared = u32_at(bytes, 8).ok_or(GlbError::TooShort { len: bytes.len() })?;
    if declared as usize != bytes.len() {
        return Err(GlbError::LengthMismatch {
            declared,
            actual: bytes.len(),
        });
    }

    let mut offset = 12;
    let mut chunk_index = 0;
    let mut json = None;
    let mut binary = None;

    while offset < bytes.len() {
        if bytes.len() - offset < 8 {
            return Err(GlbError::TruncatedChunk { offset });
        }
        let length = u32_at(bytes, offset).ok_or(GlbError::TruncatedChunk { offset })? as usize;
        let chunk_type = u32_at(bytes, offset + 4).ok_or(GlbError::TruncatedChunk { offset })?;

        let data_start = offset + 8;
        let data_end = data_start.checked_add(length).ok_or(GlbError::Overflow)?;
        if data_end > bytes.len() {
            return Err(GlbError::ChunkOutOfBounds {
                offset: data_start,
                length,
                available: bytes.len() - data_start,
            });
        }
        if !length.is_multiple_of(4) {
            return Err(GlbError::UnalignedChunk { length });
        }

        match chunk_type {
            CHUNK_JSON => {
                if json.is_some() {
                    return Err(GlbError::DuplicateJsonChunk);
                }
                if chunk_index != 0 {
                    return Err(GlbError::JsonChunkNotFirst);
                }
                json = Some(&bytes[data_start..data_end]);
            }
            CHUNK_BIN => {
                if binary.is_some() {
                    return Err(GlbError::DuplicateBinChunk);
                }
                if chunk_index == 0 {
                    return Err(GlbError::MissingJsonChunk);
                }
                binary = Some(&bytes[data_start..data_end]);
            }
            other => return Err(GlbError::UnknownChunk { found: other }),
        }

        offset = data_end;
        chunk_index += 1;
    }

    let json = json.ok_or(GlbError::MissingJsonChunk)?;
    Ok(Chunks {
        json,
        binary: binary.unwrap_or(&[]),
    })
}

/// Verilen konumdaki little-endian `u32` değerini okur.
fn u32_at(bytes: &[u8], offset: usize) -> Option<u32> {
    let end = offset.checked_add(4)?;
    let slice = bytes.get(offset..end)?;
    let array: [u8; 4] = slice.try_into().ok()?;
    Some(u32::from_le_bytes(array))
}

/// Buffer listesini doğrular: yalnız gömülü tek buffer desteklenir.
fn check_buffers(root: &Root, binary: &[u8]) -> Result<(), GlbError> {
    if let Some(buffers) = &root.buffers {
        for (index, buffer) in buffers.iter().enumerate() {
            if buffer.uri.is_some() {
                return Err(GlbError::ExternalUri { kind: "buffer" });
            }
            if index == 0 && buffer.byte_length > binary.len() {
                return Err(GlbError::BufferTooSmall {
                    index,
                    declared: buffer.byte_length,
                    available: binary.len(),
                });
            }
        }
    }
    if let Some(images) = &root.images
        && images.iter().any(|image| image.uri.is_some())
    {
        return Err(GlbError::ExternalUri { kind: "görüntü" });
    }
    Ok(())
}

/// Çözümlenmiş accessor görünümü.
struct AccessorView<'a> {
    /// BIN verisinin tamamı.
    data: &'a [u8],
    /// İlk elemanın bayt konumu.
    start: usize,
    /// Eleman sayısı.
    count: usize,
    /// Eleman başına bileşen sayısı.
    components: usize,
    /// glTF `componentType` değeri.
    component_type: u32,
    /// Elemanlar arası bayt adımı.
    stride: usize,
    /// Bir elemanın bayt boyutu.
    element_size: usize,
    /// glTF tipi (`VEC3`, `SCALAR`, ...).
    element_type: String,
}

impl AccessorView<'_> {
    /// `index`. elemanın bayt dilimini döner.
    ///
    /// Sınırlar [`accessor_data`] içinde önceden doğrulanmıştır.
    fn element(&self, index: usize) -> &[u8] {
        let start = self.start + index * self.stride;
        &self.data[start..start + self.element_size]
    }
}

/// Accessor'ı bufferView/buffer bağlamıyla çözer ve sınırlarını doğrular.
fn accessor_data<'a>(
    root: &Root,
    binary: &'a [u8],
    index: usize,
    what: &'static str,
) -> Result<AccessorView<'a>, GlbError> {
    let accessor = root
        .accessors
        .as_ref()
        .and_then(|accessors| accessors.get(index))
        .ok_or(GlbError::AccessorOutOfRange { what, index })?;

    if accessor.sparse.is_some() {
        return Err(GlbError::SparseNotSupported { what });
    }
    if accessor.normalized == Some(true) {
        return Err(GlbError::NormalizedNotSupported { what });
    }

    let components: usize = match accessor.element_type.as_str() {
        "SCALAR" => 1,
        "VEC2" => 2,
        "VEC3" => 3,
        "VEC4" => 4,
        other => {
            return Err(GlbError::UnsupportedAccessorType {
                what,
                found: other.to_string(),
            });
        }
    };

    let component_size = match accessor.component_type {
        5120 | COMPONENT_UNSIGNED_BYTE => 1,
        5122 | COMPONENT_UNSIGNED_SHORT => 2,
        COMPONENT_UNSIGNED_INT | COMPONENT_FLOAT => 4,
        other => {
            return Err(GlbError::UnsupportedComponentType { what, found: other });
        }
    };

    let element_size = components
        .checked_mul(component_size)
        .ok_or(GlbError::Overflow)?;

    let view_index = accessor
        .buffer_view
        .ok_or(GlbError::MissingBufferView { what })?;
    let view = root
        .buffer_views
        .as_ref()
        .and_then(|views| views.get(view_index))
        .ok_or(GlbError::BufferViewOutOfRange { index: view_index })?;

    if view.buffer != 0 {
        return Err(GlbError::ExternalBuffer { index: view.buffer });
    }

    let view_offset = view.byte_offset.unwrap_or(0);
    let view_end = view_offset
        .checked_add(view.byte_length)
        .ok_or(GlbError::Overflow)?;
    if view_end > binary.len() {
        return Err(GlbError::BufferViewOutOfBounds {
            index: view_index,
            offset: view_offset,
            length: view.byte_length,
            available: binary.len(),
        });
    }

    let start = view_offset
        .checked_add(accessor.byte_offset.unwrap_or(0))
        .ok_or(GlbError::Overflow)?;
    if start > view_end {
        return Err(GlbError::AccessorOutOfBounds { what });
    }

    let stride = view.byte_stride.unwrap_or(element_size);
    if stride < element_size {
        return Err(GlbError::InvalidByteStride {
            stride,
            element: element_size,
        });
    }

    let tail = if accessor.count == 0 {
        0
    } else {
        (accessor.count - 1)
            .checked_mul(stride)
            .and_then(|value| value.checked_add(element_size))
            .ok_or(GlbError::Overflow)?
    };
    let end = start.checked_add(tail).ok_or(GlbError::Overflow)?;
    if end > view_end {
        return Err(GlbError::AccessorOutOfBounds { what });
    }

    Ok(AccessorView {
        data: binary,
        start,
        count: accessor.count,
        components,
        component_type: accessor.component_type,
        stride,
        element_size,
        element_type: accessor.element_type.clone(),
    })
}

/// Accessor'ın bileşen sayısını ve glTF tipini doğrular.
fn require_components(
    view: &AccessorView<'_>,
    name: &'static str,
    expected: &'static str,
    components: usize,
) -> Result<(), GlbError> {
    if view.components == components && view.element_type == expected {
        Ok(())
    } else {
        Err(GlbError::AttributeType {
            name,
            expected,
            found: view.element_type.clone(),
        })
    }
}

/// FLOAT accessor'ı düz `f32` listesine çevirir.
fn read_f32_values(view: &AccessorView<'_>, what: &'static str) -> Result<Vec<f32>, GlbError> {
    if view.component_type != COMPONENT_FLOAT {
        return Err(GlbError::UnsupportedComponentType {
            what,
            found: view.component_type,
        });
    }

    let mut values = Vec::with_capacity(view.count * view.components);
    for index in 0..view.count {
        for chunk in view.element(index).as_chunks::<4>().0 {
            values.push(f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]));
        }
    }
    Ok(values)
}

/// İndeks accessor'ını `u32` listesine çevirir.
///
/// `UNSIGNED_BYTE`, `UNSIGNED_SHORT` ve `UNSIGNED_INT` desteklenir.
fn read_indices(view: &AccessorView<'_>) -> Result<Vec<u32>, GlbError> {
    let mut indices = Vec::with_capacity(view.count);
    match view.component_type {
        COMPONENT_UNSIGNED_BYTE => {
            for index in 0..view.count {
                indices.push(u32::from(view.element(index)[0]));
            }
        }
        COMPONENT_UNSIGNED_SHORT => {
            for index in 0..view.count {
                let element = view.element(index);
                indices.push(u32::from(u16::from_le_bytes([element[0], element[1]])));
            }
        }
        COMPONENT_UNSIGNED_INT => {
            for index in 0..view.count {
                let element = view.element(index);
                indices.push(u32::from_le_bytes([
                    element[0], element[1], element[2], element[3],
                ]));
            }
        }
        other => {
            return Err(GlbError::UnsupportedComponentType {
                what: "indeksler",
                found: other,
            });
        }
    }
    Ok(indices)
}

/// BufferView'ın bayt dilimini döner.
fn buffer_view_bytes<'a>(
    root: &Root,
    binary: &'a [u8],
    index: usize,
) -> Result<&'a [u8], GlbError> {
    let view = root
        .buffer_views
        .as_ref()
        .and_then(|views| views.get(index))
        .ok_or(GlbError::BufferViewOutOfRange { index })?;

    if view.buffer != 0 {
        return Err(GlbError::ExternalBuffer { index: view.buffer });
    }

    let offset = view.byte_offset.unwrap_or(0);
    let end = offset
        .checked_add(view.byte_length)
        .ok_or(GlbError::Overflow)?;
    if end > binary.len() {
        return Err(GlbError::BufferViewOutOfBounds {
            index,
            offset,
            length: view.byte_length,
            available: binary.len(),
        });
    }
    Ok(&binary[offset..end])
}

/// Primitive'in malzeme zincirinden gömülü dokuyu çözer.
fn read_texture(
    root: &Root,
    binary: &[u8],
    primitive: &Primitive,
) -> Result<Option<Texture>, GlbError> {
    let Some(material_index) = primitive.material else {
        return Ok(None);
    };
    let material = root
        .materials
        .as_ref()
        .and_then(|materials| materials.get(material_index))
        .ok_or(GlbError::MaterialOutOfRange {
            index: material_index,
        })?;
    let Some(pbr) = &material.pbr_metallic_roughness else {
        return Ok(None);
    };
    let Some(texture_info) = &pbr.base_color_texture else {
        return Ok(None);
    };

    let texture = root
        .textures
        .as_ref()
        .and_then(|textures| textures.get(texture_info.index))
        .ok_or(GlbError::TextureOutOfRange {
            index: texture_info.index,
        })?;
    let Some(image_index) = texture.source else {
        return Err(GlbError::MissingTextureSource);
    };
    let image = root
        .images
        .as_ref()
        .and_then(|images| images.get(image_index))
        .ok_or(GlbError::ImageOutOfRange { index: image_index })?;

    if image.uri.is_some() {
        return Err(GlbError::ExternalUri { kind: "görüntü" });
    }

    let view_index = image.buffer_view.ok_or(GlbError::MissingImageBufferView)?;
    let mime_type = image.mime_type.clone().ok_or(GlbError::MissingMimeType)?;
    let bytes = buffer_view_bytes(root, binary, view_index)?.to_vec();

    Ok(Some(Texture { mime_type, bytes }))
}
