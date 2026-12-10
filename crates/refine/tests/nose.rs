//! Burun ince ayarı testleri (sentetik veri; `tiny_model(42)` + `densify_nose`).

use naso_facemodel::densify::{DensifiedModel, densify_nose};
use naso_facemodel::rig::{Measurements, Rig};
use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, regions_from_geometry,
};
use naso_mesh::TriMesh;
use naso_refine::{
    DistanceField, NoseRefineConfig, NoseView, RefineError, normal_residual, refine_nose,
    vertex_residual,
};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

const SIZE: u32 = 320;

struct Scene {
    dense: DensifiedModel,
    mesh: TriMesh,
    cams: Vec<Camera>,
}

fn scene() -> Scene {
    let model = tiny_model(42);
    let base = model.template_mesh();
    let regions = regions_from_geometry(&base, &RegionSpec::synthetic_default(&base));
    let refs = ReferenceVertices::from_geometry(&base).unwrap();
    let topo = TopologyFile::build(&model, regions, refs).unwrap();
    let rig = Rig::build_synthetic(&model, &topo).unwrap();
    let dense = densify_nose(&model, &topo, &rig, 2).unwrap();
    let mesh = dense.subdivision.mesh.clone();
    let target = [0.0, 0.0, 0.085];
    let fov = 0.22;
    let cams = vec![
        // Önden, sol profil (90°), sağ yarı profil (45°).
        Camera::look_at([0.0, 0.0, 0.5], target, [0.0, 1.0, 0.0], 0.6, SIZE, SIZE),
        Camera::look_at([0.4, 0.0, 0.085], target, [0.0, 1.0, 0.0], fov, SIZE, SIZE),
        Camera::look_at(
            [-0.28, 0.0, 0.085 + 0.28],
            target,
            [0.0, 1.0, 0.0],
            fov,
            SIZE,
            SIZE,
        ),
    ];
    Scene { dense, mesh, cams }
}

/// Gerçek detay: sırtta 1,5 mm kemer, uçta −1 mm (normal boyunca), burun + 1 halka.
fn true_offsets(s: &Scene) -> Vec<f64> {
    let mut regions = s.dense.regions.clone();
    regions.grow(&s.mesh, "nose", 1);
    let support = regions.mask("nose").unwrap();
    let tip = s
        .mesh
        .positions
        .iter()
        .enumerate()
        .filter(|(v, _)| support[*v])
        .max_by(|a, b| a.1[2].total_cmp(&b.1[2]))
        .map(|(_, p)| *p)
        .unwrap();
    s.mesh
        .positions
        .iter()
        .enumerate()
        .map(|(v, p)| {
            if !support[v] {
                return 0.0;
            }
            let arch = 1.5e-3
                * (-(p[1] - 0.012).powi(2) / (2.0 * 0.012 * 0.012)).exp()
                * (-p[0].powi(2) / (2.0 * 0.015 * 0.015)).exp();
            let r2 = (0..3).map(|a| (p[a] - tip[a]).powi(2)).sum::<f64>();
            let tip_dip = -1.0e-3 * (-r2 / (2.0 * 0.012 * 0.012)).exp();
            arch + tip_dip
        })
        .collect()
}

fn displaced(mesh: &TriMesh, offsets: &[f64]) -> TriMesh {
    let normals = mesh.compute_vertex_normals();
    let mut out = mesh.clone();
    for (v, p) in out.positions.iter_mut().enumerate() {
        for a in 0..3 {
            p[a] += offsets[v] * normals[v][a];
        }
    }
    out
}

struct Data {
    masks: Vec<Vec<u8>>,
    normals: Vec<Vec<[f32; 3]>>,
}

/// Hedef mesh'in silüeti ve DÜZ yüz normallerinden kamera koordinatlı harita.
fn target_data(s: &Scene, target: &TriMesh) -> Data {
    let face_n = target.face_normals();
    let opts = RenderOptions {
        want_normals: false,
        want_uv: false,
        ..RenderOptions::default()
    };
    let mut masks = Vec::new();
    let mut normals = Vec::new();
    for cam in &s.cams {
        let out = CpuRenderer.render(target, cam, &opts).unwrap();
        let rot = &cam.rotation;
        let map: Vec<[f32; 3]> = out
            .face_id
            .iter()
            .map(|&f| {
                if f == u32::MAX {
                    return [0.0; 3];
                }
                let w = face_n[f as usize];
                std::array::from_fn(|i| {
                    (rot[i][0] * w[0] + rot[i][1] * w[1] + rot[i][2] * w[2]) as f32
                })
            })
            .collect();
        masks.push(out.silhouette);
        normals.push(map);
    }
    Data { masks, normals }
}

fn views<'a>(s: &'a Scene, d: &'a Data, with_normals: bool) -> Vec<NoseView<'a>> {
    (0..s.cams.len())
        .map(|k| NoseView {
            camera: &s.cams[k],
            silhouette: &d.masks[k],
            normal: with_normals.then_some(&d.normals[k][..]),
        })
        .collect()
}

fn measure(s: &Scene, v: &[[f64; 3]]) -> Measurements {
    s.dense.rig.measurements(v)
}

#[test]
fn nose_detail_is_recovered() {
    let s = scene();
    let truth = true_offsets(&s);
    let target = displaced(&s.mesh, &truth);
    let data = target_data(&s, &target);
    let cfg = NoseRefineConfig::default();
    let res = refine_nose(&s.mesh, &s.dense.regions, &views(&s, &data, true), &cfg).unwrap();

    let sil = 1.0 - res.silhouette_rms_after_px / res.silhouette_rms_before_px;
    println!(
        "silhouette rms {:.3} -> {:.3} px (reduction {:.1} %)",
        res.silhouette_rms_before_px,
        res.silhouette_rms_after_px,
        100.0 * sil
    );
    assert!(sil >= 0.5, "silüet rms azalma {sil}");

    let (nb, na) = (
        res.normal_rms_before_deg.unwrap(),
        res.normal_rms_after_deg.unwrap(),
    );
    println!("normal rms {nb:.3} -> {na:.3} deg");
    assert!(na < nb, "normal rms düşmedi: {nb} -> {na}");

    // Gerçek ofsete ortalama mutlak hata (desteği olan köşelerde).
    let support: Vec<usize> = (0..truth.len()).filter(|&v| truth[v] != 0.0).collect();
    let mae_before: f64 =
        support.iter().map(|&v| truth[v].abs()).sum::<f64>() / support.len() as f64;
    let mae_after: f64 = support
        .iter()
        .map(|&v| (res.offsets[v] - truth[v]).abs())
        .sum::<f64>()
        / support.len() as f64;
    println!(
        "offset MAE {:.3} -> {:.3} mm ({} vertices, reduction {:.1} %)",
        mae_before * 1e3,
        mae_after * 1e3,
        support.len(),
        100.0 * (1.0 - mae_after / mae_before)
    );
    assert!(
        mae_after <= 0.5 * mae_before,
        "ofset MAE {mae_before} -> {mae_after}"
    );

    // Bölge dışı yerinde, ofset sınırı.
    assert_eq!(res.outside_region_max_displacement_m, 0.0);
    assert!(res.offsets.iter().all(|h| h.abs() <= cfg.max_offset_m));

    // Rig ölçümleri hedefe yaklaşır.
    let (m0, mt, m1) = (
        measure(&s, &s.mesh.positions),
        measure(&s, &target.positions),
        measure(&s, &res.vertices),
    );
    let rows = [
        (
            "nose_length_mm",
            m0.nose_length_mm,
            mt.nose_length_mm,
            m1.nose_length_mm,
        ),
        (
            "tip_projection_mm",
            m0.tip_projection_mm,
            mt.tip_projection_mm,
            m1.tip_projection_mm,
        ),
        (
            "alar_width_mm",
            m0.alar_width_mm,
            mt.alar_width_mm,
            m1.alar_width_mm,
        ),
        (
            "nasofrontal_deg",
            m0.nasofrontal_angle_deg,
            mt.nasofrontal_angle_deg,
            m1.nasofrontal_angle_deg,
        ),
        (
            "nasolabial_deg",
            m0.nasolabial_angle_deg,
            mt.nasolabial_angle_deg,
            m1.nasolabial_angle_deg,
        ),
        (
            "dorsal_deviation_mm",
            m0.dorsal_deviation_mm,
            mt.dorsal_deviation_mm,
            m1.dorsal_deviation_mm,
        ),
    ];
    println!(
        "{:<22}{:>10}{:>10}{:>10}",
        "measure", "initial", "target", "refined"
    );
    let (mut e0, mut e1) = (0.0, 0.0);
    for (name, a, t, b) in rows {
        println!("{name:<22}{a:>10.3}{t:>10.3}{b:>10.3}");
        e0 += (a - t).abs();
        e1 += (b - t).abs();
    }
    let dorsal0 = (m0.dorsal_deviation_mm - mt.dorsal_deviation_mm).abs();
    let dorsal1 = (m1.dorsal_deviation_mm - mt.dorsal_deviation_mm).abs();
    println!("sum |err| {e0:.3} -> {e1:.3}; dorsal |err| {dorsal0:.3} -> {dorsal1:.3}");
    assert!(e1 < e0, "ölçüm hataları azalmadı: {e0} -> {e1}");
}

#[test]
fn silhouette_only_also_helps() {
    let s = scene();
    let truth = true_offsets(&s);
    let target = displaced(&s.mesh, &truth);
    let data = target_data(&s, &target);
    let res = refine_nose(
        &s.mesh,
        &s.dense.regions,
        &views(&s, &data, false),
        &NoseRefineConfig::default(),
    )
    .unwrap();
    assert!(res.normal_rms_before_deg.is_none() && res.normal_rms_after_deg.is_none());
    println!(
        "silhouette-only rms {:.3} -> {:.3}",
        res.silhouette_rms_before_px, res.silhouette_rms_after_px
    );
    assert!(res.silhouette_rms_after_px < res.silhouette_rms_before_px);
    assert_eq!(res.outside_region_max_displacement_m, 0.0);
}

#[test]
fn detail_free_target_keeps_offsets_near_zero() {
    let s = scene();
    let data = target_data(&s, &s.mesh);
    let res = refine_nose(
        &s.mesh,
        &s.dense.regions,
        &views(&s, &data, true),
        &NoseRefineConfig::default(),
    )
    .unwrap();
    let max = res.offsets.iter().fold(0.0_f64, |a, h| a.max(h.abs()));
    println!("detail-free max |h| {:.4} mm", max * 1e3);
    assert!(max < 2e-4, "detaysız hedefte ofset {max}");
    assert_eq!(res.outside_region_max_displacement_m, 0.0);
}

#[test]
fn offset_bound_is_respected() {
    let s = scene();
    let truth = true_offsets(&s);
    let target = displaced(&s.mesh, &truth);
    let data = target_data(&s, &target);
    let cfg = NoseRefineConfig {
        max_offset_m: 0.0005,
        ..NoseRefineConfig::default()
    };
    let res = refine_nose(&s.mesh, &s.dense.regions, &views(&s, &data, true), &cfg).unwrap();
    let max = res.offsets.iter().fold(0.0_f64, |a, h| a.max(h.abs()));
    println!("bounded max |h| {:.4} mm", max * 1e3);
    assert!(max <= 0.0005);
    assert!(max > 0.0);
}

#[test]
fn normal_jacobian_matches_central_difference() {
    let s = scene();
    let mut checked = 0;
    for (i, f) in s.mesh.faces.iter().enumerate().step_by(5) {
        let cam = &s.cams[i % 3];
        let normals = s.mesh.compute_vertex_normals();
        let corners = f.map(|v| s.mesh.positions[v as usize]);
        let dirs = f.map(|v| normals[v as usize]);
        let h = [0.0011, -0.0007, 0.0018];
        let target = [0.1, -0.2, -0.9];
        let Some(r) = normal_residual(cam, corners, dirs, h, target) else {
            continue;
        };
        for k in 0..3 {
            let eps = 1e-7;
            let (mut hp, mut hm) = (h, h);
            hp[k] += eps;
            hm[k] -= eps;
            let a = normal_residual(cam, corners, dirs, hp, target)
                .unwrap()
                .value;
            let b = normal_residual(cam, corners, dirs, hm, target)
                .unwrap()
                .value;
            let fd: [f64; 3] = std::array::from_fn(|c| (a[c] - b[c]) / (2.0 * eps));
            let an = r.jacobian[k];
            let norm = an.iter().map(|x| x * x).sum::<f64>().sqrt();
            if norm < 1.0 {
                continue;
            }
            let err = (0..3).map(|c| (fd[c] - an[c]).powi(2)).sum::<f64>().sqrt();
            assert!(err / norm < 1e-4, "yüz {i} köşe {k}: göreli {}", err / norm);
            checked += 1;
        }
    }
    println!("normal jacobian checked {checked} columns");
    assert!(checked >= 20, "yetersiz doğrulama: {checked}");
}

#[test]
fn silhouette_jacobian_matches_central_difference() {
    let s = scene();
    let mut mask = vec![0u8; (SIZE * SIZE) as usize];
    for y in 40..260 {
        for x in 50..230 {
            mask[(y * SIZE + x) as usize] = 1;
        }
    }
    let field = DistanceField::new(&mask, SIZE, SIZE).unwrap();
    let normals = s.mesh.compute_vertex_normals();
    let mut checked = 0;
    for cam in &s.cams {
        for v in 0..s.mesh.vertex_count() {
            let (p, n) = (s.mesh.positions[v], normals[v]);
            let Some(r) = vertex_residual(cam, &field, p, n, 0.002) else {
                continue;
            };
            if r.value < 3.0 || r.derivative.abs() < 1.0 {
                continue;
            }
            let eps = 1e-7;
            let (Some(a), Some(b)) = (
                vertex_residual(cam, &field, p, n, 0.002 + eps),
                vertex_residual(cam, &field, p, n, 0.002 - eps),
            ) else {
                continue;
            };
            let fd = (a.value - b.value) / (2.0 * eps);
            let rel = (fd - r.derivative).abs() / r.derivative.abs();
            assert!(rel < 1e-4, "köşe {v}: fd {fd} analitik {}", r.derivative);
            checked += 1;
        }
    }
    println!("silhouette jacobian checked {checked} vertices");
    assert!(checked >= 5, "yetersiz doğrulanan köşe: {checked}");
}

#[test]
fn invalid_inputs_error() {
    let s = scene();
    let data = target_data(&s, &s.mesh);
    let cfg = NoseRefineConfig::default();
    let ok = views(&s, &data, true);

    assert!(matches!(
        refine_nose(&s.mesh, &s.dense.regions, &[], &cfg),
        Err(RefineError::NoViews)
    ));

    let mut no_nose = s.dense.regions.clone();
    no_nose.sets.remove("nose");
    assert!(matches!(
        refine_nose(&s.mesh, &no_nose, &ok, &cfg),
        Err(RefineError::NoNose(_))
    ));
    let mut empty_nose = s.dense.regions.clone();
    empty_nose.sets.insert("nose".to_owned(), Vec::new());
    assert!(matches!(
        refine_nose(&s.mesh, &empty_nose, &ok, &cfg),
        Err(RefineError::NoNose(_))
    ));

    let short = vec![0u8; 10];
    let bad_mask = [NoseView {
        camera: &s.cams[0],
        silhouette: &short,
        normal: None,
    }];
    assert!(matches!(
        refine_nose(&s.mesh, &s.dense.regions, &bad_mask, &cfg),
        Err(RefineError::MaskSize { .. })
    ));

    let short_map = vec![[0.0f32; 3]; 10];
    let bad_map = [NoseView {
        camera: &s.cams[0],
        silhouette: &data.masks[0],
        normal: Some(&short_map),
    }];
    assert!(matches!(
        refine_nose(&s.mesh, &s.dense.regions, &bad_map, &cfg),
        Err(RefineError::NormalMapSize { .. })
    ));

    let empty = vec![0u8; (SIZE * SIZE) as usize];
    let blank = [NoseView {
        camera: &s.cams[0],
        silhouette: &empty,
        normal: None,
    }];
    assert!(matches!(
        refine_nose(&s.mesh, &s.dense.regions, &blank, &cfg),
        Err(RefineError::NoBoundary { .. })
    ));

    let zero_stride = NoseRefineConfig {
        normal_stride: 0,
        ..cfg
    };
    assert!(matches!(
        refine_nose(&s.mesh, &s.dense.regions, &ok, &zero_stride),
        Err(RefineError::InvalidConfig(_))
    ));
}
