//! Anatomik analiz testleri: sentetik `tiny_model(42)` ile; gerçek model varsa
//! (Git dışı, `models/flame/`) ek olarak insan aralığı denetimleri yapılır.

use std::path::PathBuf;

use naso_facemodel::FaceModel;
use naso_facemodel::rig::Rig;
use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    Anatomy, ReferenceVertices, RegionSpec, TopologyFile, detect_anatomy, regions_from_geometry,
};
use naso_mesh::TriMesh;

fn assert_profile_order(a: &Anatomy) {
    assert!(a.glabella[1] > a.nasion[1], "glabella nasion üstünde değil");
    assert!(
        a.nasion[1] > a.pronasale[1],
        "nasion pronasale üstünde değil"
    );
    assert!(a.pronasale[1] > a.subnasale[1]);
    assert!(a.subnasale[1] > a.labrale_superius[1]);
    assert!(a.labrale_superius[1] > a.stomion[1]);
    assert!(a.stomion[1] > a.labrale_inferius[1]);
    assert!(a.labrale_inferius[1] > a.pogonion[1]);
    assert!(a.pogonion[1] > a.menton[1]);
    assert!(a.nasion[1] > a.rhinion[1] && a.rhinion[1] >= a.supratip[1]);
    assert!(a.alar_left[0] > 0.0 && a.alar_right[0] < 0.0);
    assert!(a.alar_crease_left[0] > a.alar_left[0]);
    assert!(a.alar_crease_right[0] < a.alar_right[0]);
    assert!(a.eye_center_left[0] > 0.0 && a.eye_center_right[0] < 0.0);
    assert!(a.scale > 0.0);
}

fn assert_pronasale_is_front(mesh: &TriMesh, a: &Anatomy) {
    let max_z = mesh
        .positions
        .iter()
        .map(|p| p[2])
        .fold(f64::NEG_INFINITY, f64::max);
    let tip = mesh.positions[a.nose_tip_vertex as usize];
    assert!(
        (tip[2] - max_z).abs() < 1e-12,
        "burun ucu en öndeki köşe değil"
    );
    for (_, p) in a.named_points() {
        assert!(p[2] <= max_z + 1e-9);
    }
    assert!(a.pronasale[2] >= a.glabella[2] && a.pronasale[2] >= a.pogonion[2]);
}

#[test]
fn detects_ordered_landmarks_on_synthetic() {
    let model = tiny_model(42);
    let mesh = model.template_mesh();
    let a = detect_anatomy(&mesh).unwrap();
    assert_profile_order(&a);
    assert_pronasale_is_front(&mesh, &a);
    assert!(!a.eyes_detected, "sentetik modelde ayrı göz küresi yok");
    assert!(a.left_eye_ball.is_empty() && a.right_eye_ball.is_empty());
}

#[test]
fn detection_is_deterministic() {
    let mesh = tiny_model(42).template_mesh();
    assert_eq!(
        detect_anatomy(&mesh).unwrap(),
        detect_anatomy(&mesh).unwrap()
    );
}

#[test]
fn empty_mesh_is_error_not_panic() {
    let mesh = TriMesh {
        positions: Vec::new(),
        faces: Vec::new(),
        uvs: None,
        normals: None,
    };
    assert!(detect_anatomy(&mesh).is_err());
}

#[test]
fn synthetic_anatomy_pipeline_builds() {
    let model = tiny_model(42);
    let mesh = model.template_mesh();
    let a = detect_anatomy(&mesh).unwrap();
    let refs = ReferenceVertices::from_anatomy(&a);
    let regions = regions_from_geometry(&mesh, &RegionSpec::from_anatomy(&mesh, &a));
    regions.validate().unwrap();
    let topo = TopologyFile::build(&model, regions, refs).unwrap();
    let rig = Rig::build_from_anatomy(&model, &topo, &a).unwrap();
    rig.validate_against(&model).unwrap();
}

/// Gerçek FLAME 2023 Open: ölçümler insan aralığında, topoloji ve rig geçerli.
/// Dosya yoksa test atlanır.
#[test]
fn real_flame_anatomy_is_plausible() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../models/flame/flame2023_open.nfm");
    if !path.exists() {
        eprintln!("models/flame/flame2023_open.nfm yok; test atlandı");
        return;
    }
    let model = FaceModel::load(&path).expect("model yüklenemedi");
    let mesh = model.template_mesh();
    let a = detect_anatomy(&mesh).unwrap();
    assert_profile_order(&a);
    assert_pronasale_is_front(&mesh, &a);
    assert!(a.eyes_detected, "gerçek modelde iki göz küresi bekleniyor");

    let interocular = {
        let (l, r) = (a.eye_center_left, a.eye_center_right);
        ((l[0] - r[0]).powi(2) + (l[1] - r[1]).powi(2) + (l[2] - r[2]).powi(2)).sqrt() * 1000.0
    };
    assert!(
        (55.0..=72.0).contains(&interocular),
        "göz merkezleri arası {interocular:.1} mm"
    );

    let refs = ReferenceVertices::from_anatomy(&a);
    let regions = regions_from_geometry(&mesh, &RegionSpec::from_anatomy(&mesh, &a));
    regions.validate().unwrap();

    // Saçlı deri: gerçek modelde tüm saç çizgisini kapsar, yüzle örtüşmez ve
    // göz hizasının üstünde kalır.
    let scalp = &regions.sets["scalp"];
    assert!(
        (800..=2000).contains(&scalp.len()),
        "scalp {} köşe",
        scalp.len()
    );
    let face: std::collections::BTreeSet<u32> = regions.sets["face"].iter().copied().collect();
    assert!(
        scalp.iter().all(|index| !face.contains(index)),
        "scalp ∩ face boş değil"
    );
    let scalp_mean_y = scalp
        .iter()
        .map(|&index| mesh.positions[index as usize][1])
        .sum::<f64>()
        / scalp.len() as f64;
    let eye_y = a.eye_center_left[1].max(a.eye_center_right[1]);
    assert!(
        scalp_mean_y > eye_y,
        "scalp ortalama y {:.1} mm, göz merkezi y {:.1} mm",
        scalp_mean_y * 1000.0,
        eye_y * 1000.0
    );

    for name in [
        "nose",
        "lips",
        "left_eye",
        "right_eye",
        "scalp",
        "face",
        "neck",
    ] {
        assert!(!regions.sets[name].is_empty(), "{name} bölgesi boş");
    }
    // Göz küreleri ilgili göz bölgesine tümüyle dahil.
    for (ball, name) in [
        (&a.left_eye_ball, "left_eye"),
        (&a.right_eye_ball, "right_eye"),
    ] {
        let set = &regions.sets[name];
        assert!(
            ball.iter().all(|v| set.contains(v)),
            "{name} küresi bölge dışında"
        );
    }

    let topo = TopologyFile::build(&model, regions, refs).expect("topoloji kurulamadı");
    topo.validate_against(&model).unwrap();
    let rig = Rig::build_from_anatomy(&model, &topo, &a).expect("rig kurulamadı");
    rig.validate_against(&model).unwrap();

    let m = rig.measurements(&mesh.positions);
    assert!(
        (25.0..=45.0).contains(&m.alar_width_mm),
        "alar {:.1}",
        m.alar_width_mm
    );
    assert!(
        (35.0..=60.0).contains(&m.nose_length_mm),
        "uzunluk {:.1}",
        m.nose_length_mm
    );
    assert!(
        (80.0..=130.0).contains(&m.nasolabial_angle_deg),
        "nazolabiyal {:.1}",
        m.nasolabial_angle_deg
    );
    assert!(
        (105.0..=155.0).contains(&m.nasofrontal_angle_deg),
        "nazofrontal {:.1}",
        m.nasofrontal_angle_deg
    );
    assert!(
        (10.0..=40.0).contains(&m.tip_projection_mm),
        "uç projeksiyonu {:.1}",
        m.tip_projection_mm
    );
}
