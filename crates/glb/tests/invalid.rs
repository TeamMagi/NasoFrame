//! Bozuk/geçersiz GLB girdileri ve yazma doğrulaması.

mod common;

use common::{cube, glb_with_json, glb_with_json_and_bin, texture, triangle_bin};
use naso_glb::{GlbError, GlbScene, read_glb, write_glb};

fn valid_bytes() -> Vec<u8> {
    let scene = GlbScene {
        mesh: cube(),
        texture: Some(texture()),
        name: None,
        extras: None,
    };
    write_glb(&scene).expect("yazma başarılı olmalı")
}

#[test]
fn empty_input_is_rejected() {
    assert!(read_glb(&[]).is_err());
}

#[test]
fn wrong_magic_is_rejected() {
    let mut bytes = valid_bytes();
    bytes[0] ^= 0xFF;
    assert!(matches!(read_glb(&bytes), Err(GlbError::BadMagic { .. })));
}

#[test]
fn wrong_version_is_rejected() {
    let mut bytes = valid_bytes();
    bytes[4..8].copy_from_slice(&1_u32.to_le_bytes());
    assert!(matches!(
        read_glb(&bytes),
        Err(GlbError::UnsupportedVersion { found: 1 })
    ));
}

#[test]
fn truncated_header_is_rejected() {
    for length in 0..12 {
        let bytes = valid_bytes();
        assert!(
            read_glb(&bytes[..length]).is_err(),
            "uzunluk {length} hata vermeliydi"
        );
    }
}

#[test]
fn length_mismatch_is_rejected() {
    let bytes = valid_bytes();
    let mut extended = bytes.clone();
    extended.push(0);
    assert!(matches!(
        read_glb(&extended),
        Err(GlbError::LengthMismatch { .. })
    ));

    let shortened = &bytes[..bytes.len() - 1];
    assert!(matches!(
        read_glb(shortened),
        Err(GlbError::LengthMismatch { .. })
    ));
}

#[test]
fn every_truncation_returns_error_without_panic() {
    let bytes = valid_bytes();
    for length in 0..bytes.len() {
        let result = read_glb(&bytes[..length]);
        assert!(result.is_err(), "uzunluk {length} için hata bekleniyordu");
    }
    assert!(read_glb(&bytes).is_ok());
}

#[test]
fn external_buffer_uri_is_rejected() {
    let json = r#"{
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": 36, "uri": "harici.bin" }],
        "bufferViews": [{ "buffer": 0, "byteLength": 36 }],
        "accessors": [{ "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }],
        "nodes": [{ "mesh": 0 }],
        "scenes": [{ "nodes": [0] }],
        "scene": 0
    }"#;
    assert!(matches!(
        read_glb(&glb_with_json(json)),
        Err(GlbError::ExternalUri { .. })
    ));
}

#[test]
fn data_uri_image_is_rejected() {
    let json = r#"{
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": 36 }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }],
        "accessors": [{
            "bufferView": 0,
            "componentType": 5126,
            "count": 3,
            "type": "VEC3",
            "min": [0.0, 0.0, 0.0],
            "max": [1.0, 1.0, 0.0]
        }],
        "images": [{ "uri": "data:image/png;base64,AAAA", "mimeType": "image/png" }],
        "textures": [{ "source": 0 }],
        "materials": [{ "pbrMetallicRoughness": { "baseColorTexture": { "index": 0 } } }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 }, "material": 0 }] }]
    }"#;
    assert!(matches!(
        read_glb(&glb_with_json_and_bin(json, &triangle_bin())),
        Err(GlbError::ExternalUri { .. })
    ));
}

#[test]
fn texture_without_uvs_fails_on_write() {
    let mut mesh = cube();
    mesh.uvs = None;

    let scene = GlbScene {
        mesh,
        texture: Some(texture()),
        name: None,
        extras: None,
    };
    assert!(matches!(
        write_glb(&scene),
        Err(GlbError::TextureWithoutUvs)
    ));
}

#[test]
fn non_triangle_mode_is_rejected() {
    let json = r#"{
        "asset": { "version": "2.0" },
        "meshes": [{ "primitives": [{ "attributes": {}, "mode": 5 }] }]
    }"#;
    assert!(matches!(
        read_glb(&glb_with_json(json)),
        Err(GlbError::UnsupportedMode { found: 5 })
    ));
}

#[test]
fn sparse_accessor_is_rejected() {
    let json = r#"{
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": 36 }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }],
        "accessors": [{
            "bufferView": 0,
            "componentType": 5126,
            "count": 3,
            "type": "VEC3",
            "sparse": {
                "count": 1,
                "indices": { "bufferView": 0, "componentType": 5123 },
                "values": { "bufferView": 0 }
            }
        }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }]
    }"#;
    assert!(matches!(
        read_glb(&glb_with_json_and_bin(json, &triangle_bin())),
        Err(GlbError::SparseNotSupported { .. })
    ));
}

#[test]
fn normalized_accessor_is_rejected() {
    let json = r#"{
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": 36 }],
        "bufferViews": [{ "buffer": 0, "byteOffset": 0, "byteLength": 36 }],
        "accessors": [{
            "bufferView": 0,
            "componentType": 5126,
            "count": 3,
            "type": "VEC3",
            "normalized": true
        }],
        "meshes": [{ "primitives": [{ "attributes": { "POSITION": 0 } }] }]
    }"#;
    assert!(matches!(
        read_glb(&glb_with_json_and_bin(json, &triangle_bin())),
        Err(GlbError::NormalizedNotSupported { .. })
    ));
}

#[test]
fn indexes_out_of_bounds_are_rejected() {
    let json = r#"{
        "asset": { "version": "2.0" },
        "buffers": [{ "byteLength": 48 }],
        "bufferViews": [
            { "buffer": 0, "byteOffset": 0, "byteLength": 36 },
            { "buffer": 0, "byteOffset": 36, "byteLength": 12 }
        ],
        "accessors": [
            { "bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3" },
            { "bufferView": 1, "componentType": 5125, "count": 3, "type": "SCALAR" }
        ],
        "meshes": [{
            "primitives": [{ "attributes": { "POSITION": 0 }, "indices": 1 }]
        }]
    }"#;
    let mut binary = triangle_bin();
    binary.extend_from_slice(
        &[0_u32, 1, 3]
            .iter()
            .flat_map(|i| i.to_le_bytes())
            .collect::<Vec<_>>(),
    );
    assert!(matches!(
        read_glb(&glb_with_json_and_bin(json, &binary)),
        Err(GlbError::Mesh(_))
    ));
}
