//! Model davranışı testleri: LBS özellikleri, `.nfm` doğrulama ve landmark.

use std::path::PathBuf;

use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::{FaceModel, FaceModelError, FaceParams, rodrigues};

const FIXTURE: &str = "tests/fixtures/tiny42.nfm";

fn fixture_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(FIXTURE)
}

fn fixture_bytes() -> Vec<u8> {
    std::fs::read(fixture_path()).expect("fikstür okunamadı")
}

fn tiny() -> FaceModel {
    tiny_model(42)
}

fn max_difference(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .flat_map(|(p, q)| (0..3).map(move |axis| (p[axis] - q[axis]).abs()))
        .fold(0.0_f64, f64::max)
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn mat_vec(m: [[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn determinant(m: [[f64; 3]; 3]) -> f64 {
    m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])
}

fn orthonormality_error(m: [[f64; 3]; 3]) -> f64 {
    let mut worst: f64 = 0.0;
    for i in 0..3 {
        for j in 0..3 {
            let dot: f64 = (0..3).map(|k| m[k][i] * m[k][j]).sum();
            let expected = if i == j { 1.0 } else { 0.0 };
            worst = worst.max((dot - expected).abs());
        }
    }
    worst
}

/// `.nfm` baytlarını başlık ve veri bölümüne ayırır.
fn split(bytes: &[u8]) -> (serde_json::Value, Vec<u8>) {
    let json_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let header: serde_json::Value =
        serde_json::from_slice(&bytes[12..12 + json_len]).expect("başlık çözülemedi");
    let data_start = (12 + json_len).div_ceil(8) * 8;
    (header, bytes[data_start..].to_vec())
}

/// Başlık ve veri bölümünü yeniden `.nfm` baytlarına paketler.
fn join(header: &serde_json::Value, data: &[u8]) -> Vec<u8> {
    let json = serde_json::to_vec(header).expect("başlık serileşmedi");
    let mut out = b"NASOFM01".to_vec();
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    while !out.len().is_multiple_of(8) {
        out.push(0);
    }
    out.extend_from_slice(data);
    out
}

fn array_offset(header: &serde_json::Value, name: &str) -> usize {
    header["arrays"][name]["offset"].as_u64().unwrap() as usize
}

fn write_u32(data: &mut [u8], offset: usize, value: u32) {
    data[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

fn write_f64(data: &mut [u8], offset: usize, value: f64) {
    data[offset..offset + 8].copy_from_slice(&value.to_le_bytes());
}

#[test]
fn zero_params_reproduce_template_and_regressed_joints() {
    let model = tiny();
    let params = FaceParams::zeros(&model);
    let output = model.evaluate(&params).expect("değerlendirme başarısız");

    assert_eq!(output.vertices.len(), model.vertex_count());
    assert!(max_difference(&output.vertices, model.template()) < 1e-12);

    let n = model.vertex_count();
    let j = model.joint_count();
    let mut expected = vec![[0.0_f64; 3]; j];
    for (joint, target) in expected.iter_mut().enumerate() {
        let row = &model.j_regressor()[joint * n..(joint + 1) * n];
        for (&weight, vertex) in row.iter().zip(model.template()) {
            for axis in 0..3 {
                target[axis] += weight * vertex[axis];
            }
        }
    }
    assert!(max_difference(&output.joints, &expected) < 1e-12);
}

#[test]
fn shape_basis_is_linear() {
    let model = tiny();
    let s = model.shape_count();
    let beta_a: Vec<f64> = (0..s).map(|i| 0.4 * ((i % 3) as f64 - 1.0)).collect();
    let beta_b: Vec<f64> = (0..s).map(|i| -0.3 * ((i % 4) as f64 - 1.5)).collect();
    let beta_sum: Vec<f64> = beta_a.iter().zip(&beta_b).map(|(a, b)| a + b).collect();

    let eval = |shape: &[f64]| {
        let mut params = FaceParams::zeros(&model);
        params.shape = shape.to_vec();
        model
            .evaluate(&params)
            .expect("değerlendirme başarısız")
            .vertices
    };

    let v0 = eval(&[]);
    let va = eval(&beta_a);
    let vb = eval(&beta_b);
    let vab = eval(&beta_sum);

    for (index, ((a, b), sum)) in va.iter().zip(&vb).zip(&vab).enumerate() {
        let base = v0[index];
        for axis in 0..3 {
            let lhs = sum[axis] - base[axis];
            let rhs = (a[axis] - base[axis]) + (b[axis] - base[axis]);
            assert!(
                (lhs - rhs).abs() < 1e-12,
                "doğrusallık bozuldu: {lhs} vs {rhs}"
            );
        }
    }
}

#[test]
fn translation_shifts_vertices_and_joints() {
    let model = tiny();
    let translation = [0.01, -0.02, 0.03];
    let base = model
        .evaluate(&FaceParams::zeros(&model))
        .expect("değerlendirme başarısız");
    let mut params = FaceParams::zeros(&model);
    params.translation = translation;
    let shifted = model.evaluate(&params).expect("değerlendirme başarısız");

    for (before, after) in base.vertices.iter().zip(&shifted.vertices) {
        let delta = sub(*after, *before);
        assert!(max_difference(&[delta], &[translation]) < 1e-12);
    }
    for (before, after) in base.joints.iter().zip(&shifted.joints) {
        let delta = sub(*after, *before);
        assert!(max_difference(&[delta], &[translation]) < 1e-12);
    }
}

#[test]
fn root_rotation_is_rigid_without_posedirs() {
    let model = tiny().with_posedirs_zeroed();
    let rotation = [0.3, -0.2, 0.15];
    let mut params = FaceParams::zeros(&model);
    params.pose[0] = rotation;
    let output = model.evaluate(&params).expect("değerlendirme başarısız");

    let n = model.vertex_count();
    let root = &model.j_regressor()[..n];
    let mut joint0 = [0.0_f64; 3];
    for (&weight, vertex) in root.iter().zip(model.template()) {
        for axis in 0..3 {
            joint0[axis] += weight * vertex[axis];
        }
    }

    let r = rodrigues(rotation);
    for (template, posed) in model.template().iter().zip(&output.vertices) {
        let expected_delta = mat_vec(r, sub(*template, joint0));
        let expected = [
            joint0[0] + expected_delta[0],
            joint0[1] + expected_delta[1],
            joint0[2] + expected_delta[2],
        ];
        assert!(max_difference(&[expected], &[*posed]) < 1e-9);
    }
}

#[test]
fn jaw_rotation_leaves_zero_weight_vertices_in_place() {
    let model = tiny().with_posedirs_zeroed();
    let rest = model
        .evaluate(&FaceParams::zeros(&model))
        .expect("değerlendirme başarısız");

    let mut params = FaceParams::zeros(&model);
    params.pose[2] = [0.4, 0.0, 0.0];
    let posed = model.evaluate(&params).expect("değerlendirme başarısız");

    let j = model.joint_count();
    let mut checked = 0;
    for vertex in 0..model.vertex_count() {
        if model.weights()[vertex * j + 2] == 0.0 {
            checked += 1;
            assert!(max_difference(&[rest.vertices[vertex]], &[posed.vertices[vertex]]) < 1e-12);
        }
    }
    assert!(
        checked > 10,
        "çene ağırlığı sıfır olan yeterli köşe yok: {checked}"
    );
}

#[test]
fn rodrigues_is_a_rotation() {
    let cases = [
        [0.0, 0.0, 0.0],
        [1e-12, 0.0, 0.0],
        [1e-9, -2e-9, 3e-9],
        [0.5, 0.0, 0.0],
        [0.3, -0.7, 0.2],
        [std::f64::consts::PI, 0.0, 0.0],
        [std::f64::consts::PI - 1e-3, 0.0, 0.0],
        [0.0, 0.0, -std::f64::consts::PI],
    ];
    for r in cases {
        let rotation = rodrigues(r);
        assert!(orthonormality_error(rotation) < 1e-12, "dik değil: {r:?}");
        assert!(
            (determinant(rotation) - 1.0).abs() < 1e-12,
            "det 1 değil: {r:?}"
        );
    }

    let identity = rodrigues([1e-14, 0.0, 0.0]);
    for (i, row) in identity.iter().enumerate() {
        for (j, &value) in row.iter().enumerate() {
            let expected = if i == j { 1.0 } else { 0.0 };
            assert!((value - expected).abs() < 1e-12);
        }
    }

    let half_turn = rodrigues([std::f64::consts::PI, 0.0, 0.0]);
    assert!((half_turn[1][1] + 1.0).abs() < 1e-12);
    assert!((half_turn[2][2] + 1.0).abs() < 1e-12);
}

#[test]
fn nfm_round_trip_is_exact() {
    let model = tiny();
    let bytes = model.to_nfm_bytes();
    let parsed = FaceModel::from_nfm_bytes(&bytes).expect("yeniden yükleme başarısız");

    assert_eq!(parsed.to_nfm_bytes(), bytes);
    assert_eq!(parsed.vertex_count(), model.vertex_count());
    assert_eq!(parsed.face_count(), model.face_count());
    assert_eq!(parsed.joint_count(), model.joint_count());
    assert_eq!(parsed.shape_count(), model.shape_count());
    assert_eq!(parsed.expr_count(), model.expr_count());
    assert_eq!(parsed.faces(), model.faces());
    assert_eq!(parsed.template(), model.template());
    assert_eq!(parsed.parents(), model.parents());
    assert_eq!(parsed.source(), model.source());
    assert_eq!(parsed.license(), model.license());
    assert_eq!(parsed.landmark_faces(), model.landmark_faces());
    assert_eq!(parsed.landmark_bary_coords(), model.landmark_bary_coords());
}

#[test]
fn fixture_bytes_match_synthetic_model() {
    assert_eq!(fixture_bytes(), tiny().to_nfm_bytes());
}

#[test]
fn empty_and_bad_magic_are_errors() {
    assert!(matches!(
        FaceModel::from_nfm_bytes(&[]),
        Err(FaceModelError::TooShort { .. })
    ));
    assert!(matches!(
        FaceModel::from_nfm_bytes(b"NASOFMXX\x00\x00\x00\x00"),
        Err(FaceModelError::BadMagic { .. })
    ));
}

#[test]
fn every_truncation_is_an_error() {
    let bytes = fixture_bytes();
    // Başlık bölgesi bayt bayt, veri bölgesi seyrek örneklenir (test süresi).
    let header_end = 4096.min(bytes.len());
    let lengths = (0..header_end)
        .chain((header_end..bytes.len()).step_by(997))
        .chain([bytes.len() - 1]);
    for length in lengths {
        assert!(
            FaceModel::from_nfm_bytes(&bytes[..length]).is_err(),
            "{length} baytlık kesik dosya hata vermedi"
        );
    }
}

#[test]
fn bad_format_version_is_error() {
    let (mut header, data) = split(&fixture_bytes());
    header["format_version"] = serde_json::json!(2);
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::UnsupportedFormatVersion(2))
    ));
}

#[test]
fn missing_array_is_error() {
    let (mut header, data) = split(&fixture_bytes());
    header["arrays"].as_object_mut().unwrap().remove("weights");
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::MissingArray { .. })
    ));
}

#[test]
fn wrong_dtype_is_error() {
    let (mut header, data) = split(&fixture_bytes());
    header["arrays"]["shapedirs"]["dtype"] = serde_json::json!("u32");
    let count: usize = header["arrays"]["shapedirs"]["shape"]
        .as_array()
        .unwrap()
        .iter()
        .map(|dim| dim.as_u64().unwrap() as usize)
        .product();
    header["arrays"]["shapedirs"]["nbytes"] = serde_json::json!(count as u64 * 4);
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::DtypeMismatch { .. })
    ));
}

#[test]
fn out_of_bounds_offset_is_error() {
    let (mut header, data) = split(&fixture_bytes());
    header["arrays"]["weights"]["nbytes"] = serde_json::json!(data.len() + 8);
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::ByteLength { .. })
    ));
}

#[test]
fn wrong_template_shape_is_error() {
    let (mut header, data) = split(&fixture_bytes());
    header["arrays"]["v_template"]["shape"] = serde_json::json!([2, 2]);
    header["arrays"]["v_template"]["nbytes"] = serde_json::json!(32);
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::InvalidShape { .. })
    ));
}

#[test]
fn faces_out_of_range_are_error() {
    let (header, mut data) = split(&fixture_bytes());
    let offset = array_offset(&header, "faces");
    write_u32(&mut data, offset, 9999);
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::FaceIndexOutOfRange { .. })
    ));
}

#[test]
fn invalid_parents_are_error() {
    let (header, mut data) = split(&fixture_bytes());
    let offset = array_offset(&header, "parents");
    write_u32(&mut data, offset + 4, 1);
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::InvalidParent { joint: 1, .. })
    ));
}

#[test]
fn unnormalized_weights_are_error() {
    let (header, mut data) = split(&fixture_bytes());
    let offset = array_offset(&header, "weights");
    write_f64(&mut data, offset, 0.0);
    assert!(matches!(
        FaceModel::from_nfm_bytes(&join(&header, &data)),
        Err(FaceModelError::WeightsNotNormalized { vertex: 0, .. })
    ));
}

#[test]
fn landmarks_match_manual_barycentric() {
    let model = tiny();
    let template = model.template();
    let landmarks = model.landmarks(template).expect("landmark yok");
    let faces = model.landmark_faces().unwrap();
    let bary = model.landmark_bary_coords().unwrap();
    assert_eq!(landmarks.len(), faces.len());

    for ((landmark, &face), coords) in landmarks.iter().zip(faces).zip(bary) {
        let triangle = model.faces()[face as usize];
        let mut expected = [0.0_f64; 3];
        for (&corner, &weight) in triangle.iter().zip(coords) {
            for axis in 0..3 {
                expected[axis] += weight * template[corner as usize][axis];
            }
        }
        assert!(max_difference(&[*landmark], &[expected]) < 1e-15);
    }

    assert!(model.landmarks(&template[1..]).is_none());
}

#[test]
fn template_mesh_is_valid() {
    let model = tiny();
    let mesh = model.template_mesh();
    mesh.validate().expect("şablon mesh geçersiz");
    assert_eq!(mesh.vertex_count(), model.vertex_count());
    assert_eq!(mesh.face_count(), model.face_count());
}

#[test]
fn parameter_lengths_are_checked() {
    let model = tiny();
    let mut params = FaceParams::zeros(&model);
    params.shape = vec![0.0; model.shape_count() + 1];
    assert!(matches!(
        model.evaluate(&params),
        Err(FaceModelError::ShapeTooLong { .. })
    ));

    let mut params = FaceParams::zeros(&model);
    params.expression = vec![0.0; model.expr_count() + 1];
    assert!(matches!(
        model.evaluate(&params),
        Err(FaceModelError::ExpressionTooLong { .. })
    ));

    let mut params = FaceParams::zeros(&model);
    params.pose.pop();
    assert!(matches!(
        model.evaluate(&params),
        Err(FaceModelError::PoseLength { .. })
    ));

    // Kısa şekil vektörü kabul edilir.
    let mut params = FaceParams::zeros(&model);
    params.shape = vec![0.1; model.shape_count() / 2];
    assert!(model.evaluate(&params).is_ok());
}

#[test]
fn template_winds_outward() {
    let mesh = tiny().template_mesh();
    let signed_volume: f64 = mesh
        .faces
        .iter()
        .map(|f| {
            let [a, b, c] = f.map(|i| mesh.positions[i as usize]);
            (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                + a[2] * (b[0] * c[1] - b[1] * c[0]))
                / 6.0
        })
        .sum();
    assert!(signed_volume > 0.0, "işaretli hacim {signed_volume}");

    let n = mesh.positions.len() as f64;
    let centroid = mesh.positions.iter().fold([0.0; 3], |acc, p| {
        [acc[0] + p[0] / n, acc[1] + p[1] / n, acc[2] + p[2] / n]
    });
    let normals = mesh.compute_vertex_normals();
    let outward = mesh
        .positions
        .iter()
        .zip(&normals)
        .filter(|(p, nrm)| (0..3).map(|k| (p[k] - centroid[k]) * nrm[k]).sum::<f64>() > 0.0)
        .count();
    let fraction = outward as f64 / n;
    assert!(fraction >= 0.95, "dışa bakan normal oranı {fraction}");
}
