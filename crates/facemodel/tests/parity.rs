//! Python referansı (`ml/facemodel/lbs.py`) ile LBS parite testi.
//!
//! Fikstürler `crates/facemodel/tests/fixtures/` altındadır ve
//! `make_parity_fixture.py` ile üretilir. Her parametre setinde köşe ve eklem
//! farkı 1e-9 m'nin altında olmalıdır.

use std::path::PathBuf;

use naso_facemodel::{FaceModel, FaceParams};
use serde::Deserialize;

#[derive(Deserialize)]
struct Fixture {
    sets: Vec<FixtureSet>,
}

#[derive(Deserialize)]
struct FixtureSet {
    name: String,
    shape: Vec<f64>,
    expression: Vec<f64>,
    pose: Vec<[f64; 3]>,
    translation: [f64; 3],
    vertices: Vec<[f64; 3]>,
    joints: Vec<[f64; 3]>,
}

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn max_difference(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len(), "nokta sayıları farklı");
    a.iter()
        .zip(b)
        .flat_map(|(p, q)| (0..3).map(move |axis| (p[axis] - q[axis]).abs()))
        .fold(0.0_f64, f64::max)
}

#[test]
fn python_reference_matches_rust_lbs() {
    check_parity(
        &fixture_dir().join("tiny42.nfm"),
        &fixture_dir().join("tiny42_parity.json"),
    );
}

/// Gerçek FLAME 2023 Open paritesi. Dosyalar Git dışında (`models/flame/`);
/// yoksa test atlanır. Üretim:
/// `python ml/facemodel/flame_to_nfm.py models/flame/flame2023_Open.pkl --out models/flame/flame2023_open.nfm`
/// ve `python ml/facemodel/make_parity_fixture.py models/flame/flame2023_open.nfm models/flame/flame2023_open_parity.json`.
#[test]
fn real_flame_matches_python_reference() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/flame");
    let model_path = dir.join("flame2023_open.nfm");
    let fixture_path = dir.join("flame2023_open_parity.json");
    if !model_path.exists() || !fixture_path.exists() {
        eprintln!("models/flame/ içinde gerçek FLAME dosyaları yok; test atlandı");
        return;
    }
    check_parity(&model_path, &fixture_path);
}

fn check_parity(model_path: &std::path::Path, fixture_path: &std::path::Path) {
    let model = FaceModel::load(model_path).expect("model yüklenemedi");
    let fixture_json = std::fs::read(fixture_path).expect("parite fikstürü okunamadı");
    let fixture: Fixture = serde_json::from_slice(&fixture_json).expect("parite JSON'u çözülemedi");

    assert!(!fixture.sets.is_empty(), "parite seti yok");

    for set in &fixture.sets {
        let params = FaceParams {
            shape: set.shape.clone(),
            expression: set.expression.clone(),
            pose: set.pose.clone(),
            translation: set.translation,
        };
        let output = model
            .evaluate(&params)
            .unwrap_or_else(|error| panic!("{} seti değerlendirilemedi: {error}", set.name));

        let vertex_error = max_difference(&output.vertices, &set.vertices);
        let joint_error = max_difference(&output.joints, &set.joints);
        assert!(
            vertex_error < 1e-9,
            "{}: köşe farkı {vertex_error:e} (>= 1e-9)",
            set.name
        );
        assert!(
            joint_error < 1e-9,
            "{}: eklem farkı {joint_error:e} (>= 1e-9)",
            set.name
        );
    }
}
