//! Burun yoğunlaştırma testleri (sentetik `tiny_model(42)` ile).

use naso_facemodel::FaceModel;
use naso_facemodel::FaceParams;
use naso_facemodel::densify::{DensifiedModel, densify_nose};
use naso_facemodel::rig::Rig;
use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, regions_from_geometry, template_hash,
};

fn setup() -> (FaceModel, TopologyFile, Rig, DensifiedModel) {
    let model = tiny_model(42);
    let mesh = model.template_mesh();
    let regions = regions_from_geometry(&mesh, &RegionSpec::synthetic_default(&mesh));
    let refs = ReferenceVertices::from_geometry(&mesh).unwrap();
    let topo = TopologyFile::build(&model, regions, refs).unwrap();
    let rig = Rig::build_synthetic(&model, &topo).unwrap();
    let dense = densify_nose(&model, &topo, &rig, 1).unwrap();
    (model, topo, rig, dense)
}

#[test]
fn grows_vertex_count_and_nose_region_only() {
    let (model, topo, _, dense) = setup();
    let n = model.vertex_count();
    assert!(dense.subdivision.mesh.vertex_count() > n);
    assert_eq!(
        dense.regions.vertex_count,
        dense.subdivision.mesh.vertex_count()
    );
    assert_eq!(dense.base_hash, template_hash(&model));
    assert_eq!(
        &dense.subdivision.mesh.positions[..n],
        model.template(),
        "ilk N köşe aynı"
    );
    assert!(dense.regions.sets["nose"].len() > topo.regions["nose"].len());
    dense.regions.validate().unwrap();
    // Orijinal üyelik korunur (ilk N köşede aynı), tüm bölgeler orijinali kapsar.
    for (name, set) in &topo.regions {
        let dense_set = &dense.regions.sets[name];
        assert!(dense_set.len() >= set.len());
        assert_eq!(&dense_set[..set.len()], &set[..], "{name}");
    }
    // Burundan uzak bölgeler (ör. gözler) büyümez.
    for name in ["left_eye", "right_eye"] {
        assert_eq!(
            dense.regions.sets[name].len(),
            topo.regions[name].len(),
            "{name}"
        );
    }
    assert_ne!(dense.rig.template_hash, rig_hash(&model, &topo));
}

fn rig_hash(model: &FaceModel, topo: &TopologyFile) -> String {
    Rig::build_synthetic(model, topo).unwrap().template_hash
}

#[test]
fn levels_zero_keeps_rig_hash() {
    let (model, topo, rig, _) = setup();
    let same = densify_nose(&model, &topo, &rig, 0).unwrap();
    assert_eq!(same.rig.template_hash, rig.template_hash);
    assert_eq!(same.rig.tools, rig.tools);
    for (name, point) in &rig.landmarks {
        assert_eq!(same.rig.landmarks[name].vertices, point.vertices);
    }
}

#[test]
fn landmarks_and_measurements_preserved() {
    let (model, _, rig, dense) = setup();
    let base = model.template();
    let dv = dense.dense_vertices(base);
    let before = rig.landmark_positions(base);
    let after = dense.rig.landmark_positions(&dv);
    assert_eq!(before.len(), after.len());
    for (name, p) in &before {
        for k in 0..3 {
            assert!((p[k] - after[name][k]).abs() <= 1e-12, "{name}");
        }
    }
    for (name, point) in &dense.rig.landmarks {
        assert_eq!(
            dense.subdivision.mesh.faces[point.face as usize],
            point.vertices
        );
        assert!(point.bary.iter().all(|&b| b >= 0.0));
        assert!(
            (point.bary.iter().sum::<f64>() - 1.0).abs() < 1e-12,
            "{name}"
        );
    }
    let m0 = rig.measurements(base);
    let m1 = dense.rig.measurements(&dv);
    let pairs = [
        (m0.nose_length_mm, m1.nose_length_mm),
        (m0.tip_projection_mm, m1.tip_projection_mm),
        (m0.alar_width_mm, m1.alar_width_mm),
        (m0.nasofrontal_angle_deg, m1.nasofrontal_angle_deg),
        (m0.nasolabial_angle_deg, m1.nasolabial_angle_deg),
        (m0.dorsal_deviation_mm, m1.dorsal_deviation_mm),
    ];
    for (a, b) in pairs {
        assert!((a - b).abs() <= 1e-9, "{a} != {b}");
    }
}

#[test]
fn tools_work_on_dense_rig() {
    let (model, _, rig, dense) = setup();
    let base = model.template();
    let n = base.len();
    let dv = dense.dense_vertices(base);

    // Araç ağırlıkları: orijinal köşeler aynı, yeni köşeler eklenmiş, geçerli.
    for (old, new) in rig.tools.iter().zip(&dense.rig.tools) {
        assert_eq!(&new.vertices[..old.vertices.len()], &old.vertices[..]);
        assert_eq!(&new.weights[..old.weights.len()], &old.weights[..]);
        assert!(new.vertices.len() > old.vertices.len(), "{}", old.name);
        assert!(new.vertices.windows(2).all(|w| w[0] < w[1]));
        assert!(new.weights.iter().all(|&w| w > 0.0 && w <= 1.0));
    }

    let before = dense.rig.landmark_positions(&dv);
    let out_dense = dense.rig.apply_tool(&dv, "tip_projection", 2.0).unwrap();
    let after = dense.rig.landmark_positions(&out_dense);
    assert!((after["pronasale"][2] - before["pronasale"][2] - 0.002).abs() < 1e-9);

    let out_orig = rig.apply_tool(base, "tip_projection", 2.0).unwrap();
    for i in 0..n {
        for k in 0..3 {
            assert!(
                (out_dense[i][k] - out_orig[i][k]).abs() <= 1e-12,
                "köşe {i}"
            );
        }
    }
    // Doğrusal öteleme: yoğun sonuç = U · orijinal sonuç.
    let expected = dense.dense_vertices(&out_orig);
    for (p, q) in out_dense.iter().zip(&expected) {
        for k in 0..3 {
            assert!((p[k] - q[k]).abs() <= 1e-12);
        }
    }
}

#[test]
fn dense_vertices_of_evaluated_model_is_upsample() {
    let (model, _, _, dense) = setup();
    let mut params = FaceParams::zeros(&model);
    params.shape[0] = 0.8;
    params.expression[0] = -0.5;
    params.translation = [0.001, -0.002, 0.003];
    let out = model.evaluate(&params).unwrap();
    let dv = dense.dense_vertices(&out.vertices);
    let direct = dense.subdivision.upsample.apply(&out.vertices);
    assert_eq!(dv, direct);
    assert_eq!(dv.len(), dense.subdivision.mesh.vertex_count());
    assert_eq!(&dv[..out.vertices.len()], &out.vertices[..]);
}
