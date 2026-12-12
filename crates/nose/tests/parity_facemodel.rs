//! Üç rig fikstüründe bağımsız facemodel uygulamasıyla sayısal eşlik.

use naso_facemodel::rig::Rig as ReferenceRig;
use naso_nose::{AxisDef, NoseEngine, PivotDef, Rig, ToolEdit};

const TINY: &str = include_str!("../../../docs/contracts/rig/synthetic_tiny42.rig.json");
const FLAME: &str = include_str!("../../../docs/contracts/rig/flame2023_open.rig.json");
const HEAD: &str = include_str!("../../../web/fixtures/synthetic-head/head.rig.json");

fn artificial_flame() -> Vec<[f64; 3]> {
    // Gerçek FLAME geometrisi kullanılmaz; her indeks için deterministik konum.
    (0..5023)
        .map(|i| {
            [
                ((i * 37) % 101) as f64 * 0.001 - 0.05,
                ((i * 17) % 223) as f64 * 0.001 - 0.1,
                ((i * 13) % 97) as f64 * 0.001,
            ]
        })
        .collect()
}

fn head_positions() -> Vec<[f64; 3]> {
    naso_glb::read_glb(include_bytes!(
        "../../../web/fixtures/synthetic-head/head.glb"
    ))
    .unwrap()
    .mesh
    .positions
}

fn check(json: &str, base: Vec<[f64; 3]>) {
    let reference = ReferenceRig::from_json(json).unwrap();
    let rig = Rig::from_json(json).unwrap();
    let written = reference.to_json();
    let through_nose = Rig::from_json(&written).unwrap();
    assert_eq!(
        serde_json::to_value(&through_nose).unwrap(),
        serde_json::from_str::<serde_json::Value>(&written).unwrap()
    );
    let engine = NoseEngine::new(rig, base.clone()).unwrap();
    for tool in engine.tools() {
        let small = (tool.max * 1e-6).min(1e-5);
        for value in [
            tool.min,
            tool.min / 2.0,
            0.0,
            small,
            tool.max / 2.0,
            tool.max,
        ] {
            let actual = engine
                .apply(&[ToolEdit {
                    tool: tool.name.clone(),
                    value,
                }])
                .unwrap();
            let expected = reference.apply_tool(&base, &tool.name, value).unwrap();
            assert_eq!(actual.len(), base.len());
            for (index, (a, b)) in actual.iter().zip(&expected).enumerate() {
                let error = a
                    .iter()
                    .zip(b)
                    .map(|(a, b)| (a - b).powi(2))
                    .sum::<f64>()
                    .sqrt();
                assert!(
                    error < 1e-12,
                    "{}={value}, köşe {index}: hata {error} m",
                    tool.name
                );
            }
        }
    }
}

#[test]
fn synthetic_tiny42_matches_facemodel() {
    let model = naso_facemodel::synthetic::tiny_model(42);
    check(TINY, model.template().to_vec());
}

#[test]
fn flame_contract_matches_on_artificial_geometry() {
    let base = artificial_flame();
    let rig = ReferenceRig::from_json(FLAME).unwrap();
    let points = rig.landmark_positions(&base);
    for (name, a) in &points {
        for (other, b) in &points {
            if name != other {
                assert!(a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum::<f64>() > 1e-12);
            }
        }
    }
    let a = points["nasion"];
    let b = points["pronasale"];
    assert!((a[1] - b[1]).hypot(a[2] - b[2]) > 1e-6);
    check(FLAME, base);
}

#[test]
fn synthetic_head_matches_facemodel() {
    check(HEAD, head_positions());
}

#[test]
fn centroid_pivot_and_general_rotation_axes_match() {
    for axis in [
        AxisDef::Fixed([1.0, 2.0, 3.0]),
        AxisDef::Normal,
        AxisDef::Between {
            from: "nasion".into(),
            to: "pronasale".into(),
        },
    ] {
        let mut rig = Rig::from_json(HEAD).unwrap();
        let rotation = rig
            .tools
            .iter_mut()
            .find(|tool| tool.name == "tip_rotation")
            .unwrap();
        rotation.pivot = PivotDef::Centroid;
        rotation.axis = axis;
        check(&serde_json::to_string(&rig).unwrap(), head_positions());
    }
}
