//! Yazılan GLB'nin yapısal (ikili biçim + JSON) testleri.

mod common;

use common::{cube, texture};
use naso_glb::{GlbScene, write_glb};

const MAGIC: u32 = 0x4654_6C67;
const CHUNK_JSON: u32 = 0x4E4F_534A;
const CHUNK_BIN: u32 = 0x004E_4942;
const TARGET_ARRAY_BUFFER: u64 = 34962;
const TARGET_ELEMENT_ARRAY_BUFFER: u64 = 34963;

/// Verilen konumdaki little-endian `u32`.
fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("4 bayt"))
}

#[test]
fn header_and_chunks_follow_glb_spec() {
    let scene = GlbScene {
        mesh: cube(),
        texture: Some(texture()),
        name: Some("yapısal".to_string()),
        extras: Some(serde_json::json!({ "deneme": true })),
    };
    let bytes = write_glb(&scene).expect("yazma başarılı olmalı");

    assert_eq!(u32_at(&bytes, 0), MAGIC);
    assert_eq!(u32_at(&bytes, 4), 2);
    assert_eq!(u32_at(&bytes, 8) as usize, bytes.len());

    let mut offset = 12;
    let mut chunks = Vec::new();
    while offset < bytes.len() {
        let length = u32_at(&bytes, offset) as usize;
        let chunk_type = u32_at(&bytes, offset + 4);
        let start = offset + 8;
        let end = start + length;
        assert!(length.is_multiple_of(4), "chunk uzunluğu 4'ün katı değil");
        assert!(end <= bytes.len(), "chunk dosya dışına taşıyor");
        chunks.push((chunk_type, start, end));
        offset = end;
    }
    assert_eq!(offset, bytes.len(), "chunk'lar dosyayı tam örtmeli");
    assert_eq!(chunks.len(), 2, "JSON ve BIN chunk bekleniyor");
    assert_eq!(chunks[0].0, CHUNK_JSON);
    assert_eq!(chunks[1].0, CHUNK_BIN);

    let json: serde_json::Value =
        serde_json::from_slice(&bytes[chunks[0].1..chunks[0].2]).expect("JSON ayrıştırılmalı");

    assert_eq!(json["asset"]["version"], "2.0");
    assert_eq!(json["asset"]["generator"], "NasoFrame naso-glb");
    assert_eq!(json["scene"], 0);
    assert_eq!(json["scenes"][0]["nodes"][0], 0);
    assert_eq!(json["nodes"][0]["name"], "yapısal");
    assert_eq!(json["nodes"][0]["mesh"], 0);
    assert_eq!(json["meshes"][0]["name"], "yapısal");
    assert_eq!(json["meshes"][0]["extras"]["deneme"], true);

    let primitive = &json["meshes"][0]["primitives"][0];
    assert_eq!(primitive["mode"], 4);
    assert_eq!(primitive["material"], 0);

    let attributes = primitive["attributes"].as_object().expect("attributes");
    for attribute in ["POSITION", "NORMAL", "TEXCOORD_0"] {
        assert!(attributes.contains_key(attribute), "{attribute} eksik");
    }

    let position_index = attributes["POSITION"].as_u64().expect("POSITION indeksi") as usize;
    let position = &json["accessors"][position_index];
    assert_eq!(position["componentType"], 5126);
    assert_eq!(position["type"], "VEC3");
    assert_eq!(position["count"], 8);
    let min = position["min"].as_array().expect("min zorunlu");
    let max = position["max"].as_array().expect("max zorunlu");
    assert_eq!(min.len(), 3);
    assert_eq!(max.len(), 3);
    for axis in 0..3 {
        assert_eq!(min[axis].as_f64(), Some(-0.5));
        assert_eq!(max[axis].as_f64(), Some(0.5));
    }

    let index_index = primitive["indices"].as_u64().expect("indices") as usize;
    let indices = &json["accessors"][index_index];
    assert_eq!(indices["componentType"], 5125);
    assert_eq!(indices["type"], "SCALAR");
    assert_eq!(indices["count"], 36);

    // Doku zinciri.
    assert_eq!(json["images"][0]["mimeType"], "image/png");
    assert!(json["images"][0]["bufferView"].is_number());
    assert_eq!(json["textures"][0]["source"], 0);
    let pbr = &json["materials"][0]["pbrMetallicRoughness"];
    assert_eq!(pbr["baseColorTexture"]["index"], 0);
    assert_eq!(pbr["baseColorTexture"]["texCoord"], 0);
    assert_eq!(pbr["metallicFactor"], 0.0);
    assert_eq!(pbr["roughnessFactor"], 1.0);

    // BufferView hizaları ve hedefleri.
    let views = json["bufferViews"].as_array().expect("bufferViews");
    for view in views {
        let byte_offset = view["byteOffset"].as_u64().unwrap_or(0);
        assert!(
            byte_offset.is_multiple_of(4),
            "bufferView offset 4'ün katı değil"
        );
    }

    let index_view = indices["bufferView"].as_u64().expect("indices view") as usize;
    assert_eq!(
        json["bufferViews"][index_view]["target"],
        TARGET_ELEMENT_ARRAY_BUFFER
    );

    let position_view = position["bufferView"].as_u64().expect("POSITION view") as usize;
    assert_eq!(
        json["bufferViews"][position_view]["target"],
        TARGET_ARRAY_BUFFER
    );

    let normal_index = attributes["NORMAL"].as_u64().expect("NORMAL indeksi") as usize;
    let normal_view = json["accessors"][normal_index]["bufferView"]
        .as_u64()
        .expect("NORMAL view") as usize;
    assert_eq!(
        json["bufferViews"][normal_view]["target"],
        TARGET_ARRAY_BUFFER
    );

    let image_view = json["images"][0]["bufferView"]
        .as_u64()
        .expect("image view") as usize;
    assert!(json["bufferViews"][image_view]["target"].is_null());

    let bin_length = chunks[1].2 - chunks[1].1;
    let buffer_length = json["buffers"][0]["byteLength"].as_u64().unwrap() as usize;
    assert!(buffer_length > 0);
    assert!(
        buffer_length <= bin_length,
        "buffer byteLength ({buffer_length}) BIN chunk'tan büyük olamaz"
    );
    assert!(json["buffers"][0]["uri"].is_null());
}

#[test]
fn json_chunk_padding_uses_spaces() {
    let scene = GlbScene {
        mesh: cube(),
        texture: None,
        name: None,
        extras: None,
    };
    let bytes = write_glb(&scene).expect("yazma başarılı olmalı");

    let json_length = u32_at(&bytes, 12) as usize;
    let json = &bytes[20..20 + json_length];
    let padding = json.iter().rev().take_while(|&&byte| byte == b' ').count();
    assert!(padding <= 3, "dolgu en fazla 3 bayt olmalı: {padding}");

    let text = std::str::from_utf8(json).expect("JSON UTF-8 olmalı");
    let parsed: serde_json::Value = serde_json::from_str(text).expect("JSON ayrıştırılmalı");
    assert_eq!(parsed["asset"]["version"], "2.0");
}
