//! Model gerektirmeyen bütün rig ve geometri doğrulamaları.

use naso_nose::{AxisDef, NoseEngine, PivotDef, Rig, Unit};

fn setup() -> (Rig, Vec<[f64; 3]>) {
    (
        Rig::from_json(include_str!(
            "../../../docs/contracts/rig/synthetic_tiny42.rig.json"
        ))
        .unwrap(),
        naso_facemodel::synthetic::tiny_model(42)
            .template()
            .to_vec(),
    )
}

fn rejected(change: impl FnOnce(&mut Rig), code: &str) {
    let (mut rig, base) = setup();
    change(&mut rig);
    assert_eq!(rig.validate(base.len()).unwrap_err().code(), code);
    assert_eq!(NoseEngine::new(rig, base).unwrap_err().code(), code);
}

#[test]
fn version_landmarks_bary_and_references_are_checked() {
    assert_eq!(Rig::from_json("{").unwrap_err().code(), "invalid_rig");
    rejected(|rig| rig.schema_version = 2, "invalid_rig");
    rejected(
        |rig| {
            rig.landmarks.remove("nasion");
        },
        "missing_landmark",
    );
    rejected(
        |rig| rig.landmarks.get_mut("nasion").unwrap().vertices[0] = u32::MAX,
        "invalid_rig",
    );
    for bary in [
        [0.0; 3],
        [-0.1, 0.1, 1.0],
        [f64::NAN, 0.0, 1.0],
        [f64::INFINITY, 0.0, 1.0],
        [f64::NEG_INFINITY, 0.0, 1.0],
        [f64::MAX; 3],
    ] {
        rejected(
            |rig| rig.landmarks.get_mut("nasion").unwrap().bary = bary,
            "invalid_rig",
        );
    }
    rejected(
        |rig| rig.tools[0].pivot = PivotDef::Landmark("yok".into()),
        "missing_landmark",
    );
    for (from, to) in [("yok", "nasion"), ("nasion", "yok")] {
        rejected(
            |rig| {
                rig.tools[0].axis = AxisDef::Between {
                    from: from.into(),
                    to: to.into(),
                }
            },
            "missing_landmark",
        );
    }
}

#[test]
fn tool_names_strict_bounds_control_order_and_weights_are_checked() {
    rejected(|rig| rig.tools.push(rig.tools[0].clone()), "duplicate_tool");
    for (min, max) in [
        (0.0, 1.0),
        (-1.0, 0.0),
        (2.0, 3.0),
        (-3.0, -2.0),
        (1.0, -1.0),
        (f64::NAN, 1.0),
        (-1.0, f64::NAN),
        (f64::NEG_INFINITY, 1.0),
        (-1.0, f64::INFINITY),
    ] {
        rejected(
            |rig| {
                rig.tools[0].min = min;
                rig.tools[0].max = max;
            },
            "invalid_rig",
        );
    }
    rejected(|rig| rig.tools[0].vertices.clear(), "invalid_rig");
    rejected(
        |rig| {
            rig.tools[0].weights.pop();
        },
        "invalid_rig",
    );
    rejected(|rig| rig.tools[0].vertices.swap(0, 1), "invalid_rig");
    rejected(
        |rig| rig.tools[0].vertices[1] = rig.tools[0].vertices[0],
        "invalid_rig",
    );
    rejected(
        |rig| *rig.tools[0].vertices.last_mut().unwrap() = u32::MAX,
        "invalid_rig",
    );
    for weight in [-0.1, 1.1, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        rejected(|rig| rig.tools[0].weights[0] = weight, "invalid_rig");
    }
    for axis in [
        [0.0; 3],
        [f64::NAN, 0.0, 0.0],
        [0.0, f64::INFINITY, 0.0],
        [0.0, 0.0, f64::NEG_INFINITY],
    ] {
        rejected(
            |rig| rig.tools[0].axis = AxisDef::Fixed(axis),
            "invalid_rig",
        );
    }
}

#[test]
fn nonfinite_base_and_degenerate_axes_or_pivots_are_geometry_errors() {
    for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        for axis in 0..3 {
            let (rig, mut base) = setup();
            base[0][axis] = value;
            assert_eq!(
                NoseEngine::new(rig, base).unwrap_err().code(),
                "invalid_geometry"
            );
        }
    }
    let (rig, base) = setup();
    assert_eq!(
        NoseEngine::new(rig, vec![[0.0; 3]; base.len()])
            .unwrap_err()
            .code(),
        "invalid_geometry"
    );
    let (mut rig, base) = setup();
    rig.tools[0].axis = AxisDef::Between {
        from: "nasion".into(),
        to: "nasion".into(),
    };
    assert_eq!(
        NoseEngine::new(rig, base).unwrap_err().code(),
        "invalid_geometry"
    );
    let (mut rig, base) = setup();
    rig.tools[0].unit = Unit::Deg;
    rig.tools[0].pivot = PivotDef::Centroid;
    rig.tools[0].weights.fill(0.0);
    assert_eq!(
        NoseEngine::new(rig, base).unwrap_err().code(),
        "invalid_geometry"
    );
}
