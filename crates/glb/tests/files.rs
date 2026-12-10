//! Dosya okuma/yazma testleri.

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use common::{cube, texture};
use naso_glb::{GlbError, GlbScene, read_glb_file, write_glb_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Geçici dizinde benzersiz bir dosya yolu üretir.
fn unique_path() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("saat geri gitmemeli")
        .as_nanos();
    let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!(
        "naso-glb-test-{}-{nanos}-{counter}.glb",
        std::process::id()
    ))
}

#[test]
fn file_roundtrip_writes_and_reads() {
    let path = unique_path();
    let scene = GlbScene {
        mesh: cube(),
        texture: Some(texture()),
        name: Some("dosya testi".to_string()),
        extras: Some(serde_json::json!({ "kaynak": "geçici" })),
    };

    write_glb_file(&path, &scene).expect("dosyaya yazma başarılı olmalı");
    assert!(path.exists(), "dosya oluşmalı");

    let read = read_glb_file(&path).expect("dosyadan okuma başarılı olmalı");
    assert_eq!(read.mesh.positions.len(), 8);
    assert_eq!(read.mesh.faces, scene.mesh.faces);
    assert_eq!(read.name.as_deref(), Some("dosya testi"));
    assert_eq!(read.extras, scene.extras);
    assert_eq!(
        read.texture.as_ref().map(|t| t.bytes.as_slice()),
        Some(common::PNG_BYTES)
    );

    let read_normals = read.mesh.normals.expect("normaller okunmalı");
    let expected_normals = scene.mesh.normals.expect("normaller var");
    for (actual, expected) in read_normals.iter().zip(&expected_normals) {
        for axis in 0..3 {
            assert!((actual[axis] - expected[axis]).abs() < 1e-6);
        }
    }

    let read_uvs = read.mesh.uvs.expect("UV'ler okunmalı");
    let expected_uvs = scene.mesh.uvs.expect("UV'ler var");
    for (actual, expected) in read_uvs.iter().zip(&expected_uvs) {
        for axis in 0..2 {
            assert!((actual[axis] - expected[axis]).abs() < 1e-6);
        }
    }

    std::fs::remove_file(&path).expect("geçici dosya silinmeli");
}

#[test]
fn reading_missing_file_returns_io_error() {
    let path = unique_path();
    assert!(!path.exists());
    assert!(matches!(read_glb_file(&path), Err(GlbError::Io(_))));
}
