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
    let model = FaceModel::load(&fixture_dir().join("tiny42.nfm")).expect("model yüklenemedi");
    let fixture_json =
        std::fs::read(fixture_dir().join("tiny42_parity.json")).expect("parite fikstürü okunamadı");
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
