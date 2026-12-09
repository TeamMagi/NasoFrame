//! Topoloji sözleşmesi testleri (sentetik `tiny_model(42)` ile).

use naso_facemodel::FaceModel;
use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    REGION_NAMES, ReferenceVertices, RegionSpec, Regions, TopologyError, TopologyFile, check_axes,
    cylindrical_uv_split, regions_from_geometry, template_hash,
};
use naso_glb::{GlbScene, read_glb, write_glb};

fn setup() -> (FaceModel, naso_mesh::TriMesh, Regions, ReferenceVertices) {
    let model = tiny_model(42);
    let mesh = model.template_mesh();
    let regions = regions_from_geometry(&mesh, &RegionSpec::synthetic_default(&mesh));
    let refs = ReferenceVertices::from_geometry(&mesh).unwrap();
    (model, mesh, regions, refs)
}

#[test]
fn axes_pass_on_synthetic() {
    let (_, mesh, _, r) = setup();
    check_axes(&mesh, r.nose_tip, r.chin, r.left_eye, r.right_eye).unwrap();
}

#[test]
fn axes_fail_when_x_flipped() {
    let (_, mut mesh, _, r) = setup();
    for p in &mut mesh.positions {
        p[0] = -p[0];
    }
    let err = check_axes(&mesh, r.nose_tip, r.chin, r.left_eye, r.right_eye).unwrap_err();
    assert!(matches!(err, TopologyError::Axis { .. }));
}

#[test]
fn axes_fail_when_z_flipped_or_bad_index() {
    let (_, mut mesh, _, r) = setup();
    assert!(check_axes(&mesh, 99_999, r.chin, r.left_eye, r.right_eye).is_err());
    for p in &mut mesh.positions {
        p[2] = -p[2];
    }
    assert!(check_axes(&mesh, r.nose_tip, r.chin, r.left_eye, r.right_eye).is_err());
}

#[test]
fn regions_validate_and_contents() {
    let (_, mesh, regions, r) = setup();
    regions.validate().unwrap();
    for name in REGION_NAMES {
        assert!(regions.sets.contains_key(name), "{name} yok");
    }
    let nose = &regions.sets["nose"];
    assert!(!nose.is_empty());
    assert!(nose.contains(&r.nose_tip));
    let left = &regions.sets["left_eye"];
    let right = &regions.sets["right_eye"];
    assert!(!left.is_empty() && !right.is_empty());
    assert!(left.iter().all(|&i| mesh.positions[i as usize][0] > 0.0));
    assert!(right.iter().all(|&i| mesh.positions[i as usize][0] < 0.0));
    assert!(left.iter().all(|i| !right.contains(i)));
}

#[test]
fn regions_masks_and_grow() {
    let (_, mesh, mut regions, _) = setup();
    let mask = regions.mask("nose").unwrap();
    assert_eq!(mask.len(), mesh.positions.len());
    assert_eq!(
        mask.iter().filter(|&&b| b).count(),
        regions.sets["nose"].len()
    );
    assert!(regions.mask("yok").is_none());
    assert!(regions.face_mask(&mesh, "yok").is_none());
    let fm = regions.face_mask(&mesh, "face").unwrap();
    let face_vertices = regions.mask("face").unwrap();
    assert_eq!(fm.len(), mesh.faces.len());
    assert!(fm.iter().any(|&b| b));
    assert!(fm.iter().any(|&b| !b));
    for (f, &inside) in mesh.faces.iter().zip(&fm) {
        assert_eq!(inside, f.iter().all(|&v| face_vertices[v as usize]));
    }
    let nose_faces = regions.face_mask(&mesh, "nose").unwrap();
    for (f, &inside) in mesh.faces.iter().zip(&nose_faces) {
        assert_eq!(inside, f.iter().all(|&v| mask[v as usize]));
    }

    let before = regions.sets["nose"].clone();
    regions.grow(&mesh, "nose", 1);
    let after = &regions.sets["nose"];
    assert!(after.len() > before.len());
    assert!(before.iter().all(|i| after.contains(i)));
    assert!(after.windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn regions_validate_rejects_bad_sets() {
    let (_, _, regions, _) = setup();
    let mut bad = regions.clone();
    bad.sets.insert("scalp".into(), vec![3, 3]);
    assert!(bad.validate().is_err());
    let mut bad = regions.clone();
    bad.sets
        .insert("scalp".into(), vec![bad.vertex_count as u32]);
    assert!(bad.validate().is_err());
    let mut bad = regions.clone();
    let l = bad.sets["left_eye"].clone();
    bad.sets.insert("right_eye".into(), l);
    assert!(bad.validate().is_err());
    let mut bad = regions;
    bad.sets.insert("face".into(), vec![]);
    assert!(bad.validate().is_err());
}

#[test]
fn uv_split_properties() {
    let (_, mesh, _, r) = setup();
    let n = mesh.positions.len();
    let split = cylindrical_uv_split(&mesh);
    split.mesh.validate().unwrap();
    assert_eq!(split.mesh.faces.len(), mesh.faces.len());
    assert_eq!(split.source_vertex.len(), split.mesh.positions.len());
    assert!(split.mesh.positions.len() > n, "dikiş kopyası beklenir");
    assert_eq!(&split.mesh.positions[..n], &mesh.positions[..]);
    for (i, &s) in split.source_vertex.iter().enumerate() {
        if i < n {
            assert_eq!(s as usize, i);
        }
        assert_eq!(split.mesh.positions[i], mesh.positions[s as usize]);
    }
    let uvs = split.mesh.uvs.as_ref().unwrap();
    assert_eq!(uvs.len(), split.mesh.positions.len());
    for uv in uvs {
        assert!(uv[0].is_finite() && (0.0..=1.0).contains(&uv[0]));
        assert!(uv[1].is_finite() && (0.0..=1.0).contains(&uv[1]));
    }
    for f in &split.mesh.faces {
        let u: Vec<f64> = f.iter().map(|&i| uvs[i as usize][0]).collect();
        let spread =
            u.iter().cloned().fold(f64::MIN, f64::max) - u.iter().cloned().fold(f64::MAX, f64::min);
        assert!(spread <= 0.5 + 1e-12, "u yayılımı {spread}");
    }
    assert!((uvs[r.nose_tip as usize][0] - 0.5).abs() < 0.05);
}

#[test]
fn file_round_trip_and_validate() {
    let (model, mesh, regions, refs) = setup();
    let file = TopologyFile::build(&model, regions, refs).unwrap();
    assert_eq!(file.schema_version, 1);
    assert_eq!(file.model.template_hash, template_hash(&model));
    assert_eq!(file.model.template_hash.len(), 16);
    let json = file.to_json();
    let back = TopologyFile::from_json(&json).unwrap();
    assert_eq!(back, file);
    assert_eq!(back.to_json(), json);
    back.validate_against(&model).unwrap();
    assert_eq!(
        back.split_mesh(&model).positions.len(),
        file.uv.split_vertex_count
    );
    assert_eq!(mesh.positions.len(), file.model.vertex_count);
    assert!(TopologyFile::from_json("{ bozuk").is_err());
}

#[test]
fn validate_against_wrong_model_fails() {
    let (model, _, regions, refs) = setup();
    let file = TopologyFile::build(&model, regions, refs).unwrap();

    // Farklı tohum yalnız baz vektörlerini değiştirir, şablonu değil; bu yüzden
    // şablonu farklı bir model kurulur: bir köşe koordinatı bozulur.
    let mut bytes = model.to_nfm_bytes();
    let needle = model.template()[1][0].to_le_bytes();
    let at = bytes
        .windows(8)
        .position(|w| w == needle)
        .expect("şablon baytları bulunamadı");
    bytes[at] ^= 0x01;
    let other = FaceModel::from_nfm_bytes(&bytes).unwrap();
    assert_ne!(template_hash(&other), template_hash(&model));
    let err = file.validate_against(&other).unwrap_err();
    assert!(matches!(err, TopologyError::File { .. }));
    assert!(err.to_string().contains("template_hash"));

    // Aynı sayılar, yalnız hash bozuk.
    let json = file
        .to_json()
        .replace(&file.model.template_hash, "0000000000000000");
    let tampered = TopologyFile::from_json(&json).unwrap();
    assert!(tampered.validate_against(&model).is_err());
}

#[test]
fn fixture_matches_generator_output() {
    let (model, _, regions, refs) = setup();
    let mut json = TopologyFile::build(&model, regions, refs)
        .unwrap()
        .to_json();
    json.push('\n');
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/contracts/topology/synthetic_tiny42.topology.json"
    );
    let on_disk = std::fs::read_to_string(path).expect("fikstür yok; write_topology çalıştırın");
    assert_eq!(on_disk.replace("\r\n", "\n"), json);
    TopologyFile::from_json(&on_disk)
        .unwrap()
        .validate_against(&model)
        .unwrap();
}

#[test]
fn split_mesh_glb_round_trip_keeps_order_and_uv() {
    let (model, _, regions, refs) = setup();
    let file = TopologyFile::build(&model, regions, refs).unwrap();
    let split = file.split_mesh(&model);
    let bytes = write_glb(&GlbScene {
        mesh: split.clone(),
        texture: None,
        name: Some("topology".into()),
        extras: None,
    })
    .unwrap();
    let back = read_glb(&bytes).unwrap().mesh;
    assert_eq!(back.positions.len(), split.positions.len());
    assert_eq!(back.faces, split.faces);
    for (a, b) in back.positions.iter().zip(&split.positions) {
        for k in 0..3 {
            assert!((a[k] - b[k]).abs() < 1e-6);
        }
    }
    let (ua, ub) = (back.uvs.unwrap(), split.uvs.unwrap());
    for (a, b) in ua.iter().zip(&ub) {
        assert!((a[0] - b[0]).abs() < 1e-6 && (a[1] - b[1]).abs() < 1e-6);
    }
}
