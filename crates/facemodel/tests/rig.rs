//! Rig sözleşmesi testleri (sentetik `tiny_model(42)` ile).

use std::collections::BTreeMap;

use naso_facemodel::FaceModel;
use naso_facemodel::rig::{
    AxisDef, PivotDef, REQUIRED_LANDMARKS, Rig, RigError, SurfacePoint, TOOL_NAMES, ToolDef, Unit,
    ZONE_RINGS,
};
use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, Regions, TopologyFile, regions_from_geometry,
};

fn setup() -> (FaceModel, TopologyFile, Rig) {
    let model = tiny_model(42);
    let mesh = model.template_mesh();
    let regions = regions_from_geometry(&mesh, &RegionSpec::synthetic_default(&mesh));
    let refs = ReferenceVertices::from_geometry(&mesh).unwrap();
    let topo = TopologyFile::build(&model, regions, refs).unwrap();
    let rig = Rig::build_synthetic(&model, &topo).unwrap();
    (model, topo, rig)
}

fn tool<'a>(rig: &'a Rig, name: &str) -> &'a ToolDef {
    rig.tools.iter().find(|t| t.name == name).unwrap()
}

#[test]
fn build_validates_and_json_round_trips() {
    let (model, _, rig) = setup();
    rig.validate_against(&model).unwrap();
    assert_eq!(rig.schema_version, 1);
    let names: Vec<&str> = rig.tools.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, TOOL_NAMES);

    let json = rig.to_json();
    let back = Rig::from_json(&json).unwrap();
    assert_eq!(back, rig);
    assert_eq!(back.to_json(), json);
    assert!(matches!(Rig::from_json("{"), Err(RigError::Json(_))));
}

#[test]
fn fixture_matches_generator_output() {
    let (_, _, rig) = setup();
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/contracts/rig/synthetic_tiny42.rig.json"
    );
    let on_disk = std::fs::read_to_string(path).expect("fikstür okunamadı");
    let mut expected = rig.to_json();
    expected.push('\n');
    assert_eq!(on_disk.replace("\r\n", "\n"), expected);
}

#[test]
fn build_is_deterministic() {
    let (_, _, a) = setup();
    let (_, _, b) = setup();
    assert_eq!(a, b);
    assert_eq!(a.to_json(), b.to_json());
}

#[test]
fn required_landmarks_and_geometry() {
    let (model, topo, rig) = setup();
    for name in REQUIRED_LANDMARKS {
        assert!(rig.landmarks.contains_key(name), "{name} yok");
    }
    let p = rig.landmark_positions(model.template());
    assert_eq!(p.len(), rig.landmarks.len());

    // pronasale en büyük z'lerin ilk %2'sinde.
    let mut zs: Vec<f64> = model.template().iter().map(|v| v[2]).collect();
    zs.sort_by(|a, b| b.total_cmp(a));
    let top = ((zs.len() as f64 * 0.02).ceil() as usize).max(1);
    assert!(p["pronasale"][2] >= zs[top - 1] - 1e-12);
    let tip = model.template()[topo.reference_vertices.nose_tip as usize];
    for i in 0..3 {
        assert!((p["pronasale"][i] - tip[i]).abs() < 1e-12);
    }

    assert!(p["alar_left"][0] > p["alar_right"][0]);
    assert!(p["alar_crease_left"][0] > p["alar_crease_right"][0]);
    assert!(p["nasion"][1] > p["pronasale"][1]);
    assert!(p["glabella"][1] > p["nasion"][1]);
    assert!(p["subnasale"][1] < p["pronasale"][1]);
    assert!(p["labrale_superius"][1] < p["subnasale"][1]);

    let m = rig.measurements(model.template());
    for v in [
        m.nose_length_mm,
        m.tip_projection_mm,
        m.alar_width_mm,
        m.nasofrontal_angle_deg,
        m.nasolabial_angle_deg,
        m.dorsal_deviation_mm,
    ] {
        assert!(v.is_finite());
    }
    assert!(m.nose_length_mm > 0.0 && m.alar_width_mm > 0.0);
}

/// Her nokta tek köşeye oturan, elle yerleştirilmiş küçük test rig'i.
fn hand_rig(points: &[(&str, [f64; 3])]) -> (Rig, Vec<[f64; 3]>) {
    let mut landmarks = BTreeMap::new();
    let mut vertices = Vec::new();
    for (i, (name, position)) in points.iter().enumerate() {
        let k = i as u32;
        landmarks.insert(
            (*name).to_owned(),
            SurfacePoint {
                face: 0,
                bary: [1.0, 0.0, 0.0],
                vertices: [k, k, k],
            },
        );
        vertices.push(*position);
    }
    let rig = Rig {
        schema_version: 1,
        template_hash: String::new(),
        landmarks,
        tools: Vec::new(),
    };
    (rig, vertices)
}

#[test]
fn measurements_match_analytic_values() {
    let (rig, vertices) = hand_rig(&[
        ("glabella", [0.0, 0.045, 0.0]),
        ("nasion", [0.0, 0.030, 0.0]),
        ("rhinion", [0.0, 0.030, 0.030]),
        ("supratip", [0.0, 0.010, 0.025]),
        ("pronasale", [0.0, 0.0, 0.030]),
        ("columella", [0.0, -0.010, 0.015]),
        ("subnasale", [0.0, -0.010, 0.005]),
        ("labrale_superius", [0.0, -0.020, 0.005]),
        ("alar_left", [0.015, -0.010, 0.0]),
        ("alar_right", [-0.015, -0.010, 0.0]),
        ("alar_crease_left", [0.017, -0.012, 0.0]),
        ("alar_crease_right", [-0.017, -0.012, 0.0]),
    ]);
    let m = rig.measurements(&vertices);
    let eps = 1e-9;
    assert!((m.nose_length_mm - 30.0 * 2.0_f64.sqrt()).abs() < eps);
    assert!((m.tip_projection_mm - 25.0).abs() < eps);
    assert!((m.alar_width_mm - 30.0).abs() < eps);
    assert!((m.nasofrontal_angle_deg - 135.0).abs() < eps);
    assert!((m.nasolabial_angle_deg - 90.0).abs() < eps);
    assert!((m.dorsal_deviation_mm - 15.0 * 2.0_f64.sqrt()).abs() < eps);

    let p = rig.landmark_positions(&vertices);
    assert_eq!(p["rhinion"], [0.0, 0.030, 0.030]);
}

#[test]
fn measurements_are_nan_when_landmark_missing() {
    let (mut rig, vertices) = hand_rig(&[("nasion", [0.0; 3]), ("pronasale", [0.0, 0.0, 0.01])]);
    let m = rig.measurements(&vertices);
    assert!((m.nose_length_mm - 10.0).abs() < 1e-9);
    assert!(m.alar_width_mm.is_nan() && m.nasolabial_angle_deg.is_nan());
    rig.landmarks.clear();
    assert!(rig.landmark_positions(&vertices).is_empty());
}

#[test]
fn zero_value_returns_identical_vertices() {
    let (model, _, rig) = setup();
    for name in TOOL_NAMES {
        let out = rig.apply_tool(model.template(), name, 0.0).unwrap();
        assert_eq!(out, model.template(), "{name}");
    }
}

#[test]
fn only_tool_vertices_change() {
    let (model, _, rig) = setup();
    let base = model.template();
    for name in TOOL_NAMES {
        let def = tool(&rig, name);
        let out = rig.apply_tool(base, name, 1.0).unwrap();
        assert_eq!(out.len(), base.len());
        let mut changed = 0;
        for (i, (a, b)) in base.iter().zip(&out).enumerate() {
            if def.vertices.binary_search(&(i as u32)).is_err() {
                assert_eq!(a, b, "{name}: köşe {i} araç dışında ama değişti");
            } else if a != b {
                changed += 1;
            }
        }
        assert!(changed > 0, "{name}: hiçbir köşe değişmedi");
    }
}

#[test]
fn tip_projection_moves_tip_by_exact_mm() {
    let (model, _, rig) = setup();
    let base = model.template();
    let before = rig.landmark_positions(base);
    let out = rig.apply_tool(base, "tip_projection", 2.0).unwrap();
    let after = rig.landmark_positions(&out);
    assert!((after["pronasale"][2] - before["pronasale"][2] - 0.002).abs() < 1e-9);
    assert!((after["pronasale"][0] - before["pronasale"][0]).abs() < 1e-12);
    assert!((after["pronasale"][1] - before["pronasale"][1]).abs() < 1e-12);
    let m0 = rig.measurements(base);
    let m1 = rig.measurements(&out);
    // subnasale da düşük ağırlıkla (≈0.01) kaydığı için ölçüm 2 mm'ye çok yakındır.
    assert!((m1.tip_projection_mm - m0.tip_projection_mm - 2.0).abs() < 0.1);
    // Negatif değer geri çeker.
    let back = rig.apply_tool(base, "tip_projection", -3.0).unwrap();
    assert!(rig.landmark_positions(&back)["pronasale"][2] < before["pronasale"][2]);
}

#[test]
fn alar_width_is_symmetric_and_narrows() {
    let (model, _, rig) = setup();
    let base = model.template();
    let m0 = rig.measurements(base);
    let out = rig.apply_tool(base, "alar_width", -2.0).unwrap();
    let m1 = rig.measurements(&out);
    let narrowed = m0.alar_width_mm - m1.alar_width_mm;
    assert!(narrowed > 0.0 && narrowed <= 2.0 + 1e-9, "{narrowed}");
    let wider = rig.apply_tool(base, "alar_width", 2.0).unwrap();
    assert!(rig.measurements(&wider).alar_width_mm > m0.alar_width_mm);

    // Ayna köşe çiftlerinde kayma eşit ve zıt; yalnız X değişir.
    let def = tool(&rig, "alar_width");
    let mut pairs = 0;
    for &i in &def.vertices {
        let p = base[i as usize];
        if p[0].abs() < 1e-4 {
            continue;
        }
        let mirror = def.vertices.iter().copied().find(|&j| {
            let q = base[j as usize];
            (q[0] + p[0]).abs() < 1e-9 && (q[1] - p[1]).abs() < 1e-9 && (q[2] - p[2]).abs() < 1e-9
        });
        let Some(j) = mirror else { continue };
        let weight = |v: u32| def.weights[def.vertices.binary_search(&v).unwrap()];
        if weight(i) != 1.0 || weight(j) != 1.0 {
            continue;
        }
        let di = out[i as usize][0] - p[0];
        let dj = out[j as usize][0] - base[j as usize][0];
        assert!((di + dj).abs() < 1e-9, "{i}/{j}: {di} {dj}");
        assert!(di.abs() > 0.0 && di.signum() == -p[0].signum());
        assert_eq!(out[i as usize][1], p[1]);
        assert_eq!(out[i as usize][2], p[2]);
        pairs += 1;
    }
    assert!(pairs >= 2, "ayna çifti bulunamadı");
}

#[test]
fn tip_rotation_keeps_pivot_fixed_and_lifts_tip() {
    let (model, _, rig) = setup();
    let base = model.template();
    let before = rig.landmark_positions(base);
    let out = rig.apply_tool(base, "tip_rotation", 10.0).unwrap();
    let after = rig.landmark_positions(&out);
    for i in 0..3 {
        assert!((after["subnasale"][i] - before["subnasale"][i]).abs() < 1e-12);
    }
    // Pozitif değer: uç yukarı döner; pivota uzaklık korunur.
    assert!(after["pronasale"][1] > before["pronasale"][1]);
    let d = |a: [f64; 3], b: [f64; 3]| {
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    let r0 = d(before["pronasale"], before["subnasale"]);
    let r1 = d(after["pronasale"], after["subnasale"]);
    assert!((r0 - r1).abs() < 1e-12);
    let down = rig.apply_tool(base, "tip_rotation", -10.0).unwrap();
    assert!(rig.landmark_positions(&down)["pronasale"][1] < before["pronasale"][1]);
}

#[test]
fn dorsal_hump_moves_along_profile_normal() {
    let (model, _, rig) = setup();
    let base = model.template();
    let out = rig.apply_tool(base, "dorsal_hump", 2.0).unwrap();
    let def = tool(&rig, "dorsal_hump");
    assert_eq!(def.axis, AxisDef::Normal);
    for &i in &def.vertices {
        let d = [
            out[i as usize][0] - base[i as usize][0],
            out[i as usize][1] - base[i as usize][1],
            out[i as usize][2] - base[i as usize][2],
        ];
        assert!(d[0].abs() < 1e-12);
        assert!(d[1] >= 0.0 && d[2] >= 0.0 && d[1] + d[2] > 0.0);
        let len = (d[1] * d[1] + d[2] * d[2]).sqrt();
        let w = def.weights[def.vertices.binary_search(&i).unwrap()];
        assert!((len - w * 0.002).abs() < 1e-12);
    }
}

#[test]
fn bridge_width_and_nose_length_work() {
    let (model, _, rig) = setup();
    let base = model.template();
    let wide = rig.apply_tool(base, "bridge_width", 2.0).unwrap();
    let def = tool(&rig, "bridge_width");
    for &i in &def.vertices {
        let dx = wide[i as usize][0] - base[i as usize][0];
        if base[i as usize][0].abs() > 1e-3 {
            assert!(dx * base[i as usize][0] > 0.0, "köprü dışa genişlemedi");
            assert!((dx.abs() - 0.001).abs() < 1e-9);
        }
    }
    let m0 = rig.measurements(base);
    let longer = rig.apply_tool(base, "nose_length", 4.0).unwrap();
    let m1 = rig.measurements(&longer);
    assert!(m1.nose_length_mm > m0.nose_length_mm);
}

#[test]
fn out_of_range_and_unknown_tool_are_errors() {
    let (model, _, rig) = setup();
    let base = model.template();
    assert!(matches!(
        rig.apply_tool(base, "tip_projection", 3.5),
        Err(RigError::ValueOutOfRange { .. })
    ));
    assert!(matches!(
        rig.apply_tool(base, "tip_projection", -3.5),
        Err(RigError::ValueOutOfRange { .. })
    ));
    assert!(matches!(
        rig.apply_tool(base, "alar_width", f64::NAN),
        Err(RigError::ValueOutOfRange { .. })
    ));
    assert!(matches!(
        rig.apply_tool(base, "dorsal_hump", 2.5),
        Err(RigError::ValueOutOfRange { .. })
    ));
    assert!(rig.apply_tool(base, "dorsal_hump", 2.0).is_ok());
    assert!(matches!(
        rig.apply_tool(base, "yok", 1.0),
        Err(RigError::UnknownTool(_))
    ));
    // Çok kısa köşe dizisi panik değil hata verir.
    assert!(rig.apply_tool(&base[..10], "tip_projection", 1.0).is_err());
}

#[test]
fn weights_are_valid_and_confined_to_nose_zone() {
    let (model, topo, rig) = setup();
    let mesh = model.template_mesh();
    let mut regions = Regions {
        vertex_count: model.vertex_count(),
        sets: topo.regions.clone(),
    };
    let core_nose = regions.sets["nose"].clone();
    regions.grow(&mesh, "nose", ZONE_RINGS);
    let zone = &regions.sets["nose"];

    for def in &rig.tools {
        assert_eq!(def.vertices.len(), def.weights.len());
        assert!(def.weights.iter().all(|w| (0.0..=1.0).contains(w)));
        assert!(
            def.weights.contains(&1.0),
            "{}: ağırlığı 1 köşe yok",
            def.name
        );
        assert!(def.vertices.windows(2).all(|w| w[0] < w[1]));
        for v in &def.vertices {
            assert!(
                zone.binary_search(v).is_ok(),
                "{}: {v} bölge dışı",
                def.name
            );
        }
        assert!(def.min < 0.0 && def.max > 0.0);
    }
    // Bölge dışındaki köşelere dokunulmaz (halka sınırı gerçekten daraltıyor).
    let touched: usize = rig.tools.iter().map(|t| t.vertices.len()).sum();
    assert!(touched < rig.tools.len() * zone.len() + 1);
    assert!(core_nose.len() <= zone.len());

    let bounds: Vec<(&str, Unit, f64, f64)> = vec![
        ("dorsal_hump", Unit::Mm, -4.0, 2.0),
        ("tip_projection", Unit::Mm, -3.0, 3.0),
        ("tip_rotation", Unit::Deg, -10.0, 15.0),
        ("alar_width", Unit::Mm, -4.0, 2.0),
        ("bridge_width", Unit::Mm, -3.0, 2.0),
        ("nose_length", Unit::Mm, -4.0, 4.0),
    ];
    for (name, unit, min, max) in bounds {
        let t = tool(&rig, name);
        assert_eq!((t.unit, t.min, t.max), (unit, min, max), "{name}");
    }
    assert_eq!(
        tool(&rig, "tip_rotation").pivot,
        PivotDef::Landmark("subnasale".to_owned())
    );
}

#[test]
fn validate_against_rejects_bad_files() {
    let (model, _, rig) = setup();

    let mut r = rig.clone();
    r.template_hash = "0000000000000000".to_owned();
    assert!(matches!(
        r.validate_against(&model),
        Err(RigError::Invalid { .. })
    ));

    let mut r = rig.clone();
    r.schema_version = 2;
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.tools[0].vertices[0] = model.vertex_count() as u32;
    r.tools[0].vertices.sort_unstable();
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.landmarks.get_mut("nasion").unwrap().face = model.face_count() as u32;
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.landmarks.get_mut("nasion").unwrap().vertices = [0, 1, 2];
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.landmarks.get_mut("nasion").unwrap().bary = [0.5, 0.5, 0.5];
    assert!(r.validate_against(&model).is_err());

    for name in REQUIRED_LANDMARKS {
        let mut r = rig.clone();
        r.landmarks.remove(name);
        assert!(
            matches!(r.validate_against(&model), Err(RigError::MissingLandmark(n)) if n == name),
            "{name}"
        );
    }

    let mut r = rig.clone();
    r.tools[1].weights[0] = 1.5;
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.tools[1].weights.pop();
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.tools[1].vertices.swap(0, 1);
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.tools[1].min = 1.0;
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.tools[2].pivot = PivotDef::Landmark("yok".to_owned());
    assert!(matches!(
        r.validate_against(&model),
        Err(RigError::MissingLandmark(_))
    ));

    let mut r = rig.clone();
    r.tools[1].axis = AxisDef::Fixed([0.0; 3]);
    assert!(r.validate_against(&model).is_err());

    let mut r = rig.clone();
    r.tools.push(r.tools[0].clone());
    assert!(r.validate_against(&model).is_err());
}
