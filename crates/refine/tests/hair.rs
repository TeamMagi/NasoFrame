//! Saç hacmi testleri (sentetik veri).

use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{RegionSpec, Regions, regions_from_geometry};
use naso_mesh::TriMesh;
use naso_refine::{
    DistanceField, HairConfig, HairView, RefineError, fit_hair_volume, vertex_residual,
};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

const SIZE: u32 = 384;

struct Scene {
    mesh: TriMesh,
    regions: Regions,
    cams: Vec<Camera>,
}

fn scene() -> Scene {
    let mesh = tiny_model(42).template_mesh();
    let regions = regions_from_geometry(&mesh, &RegionSpec::synthetic_default(&mesh));
    let fov = 0.35;
    let target = [0.0, 0.02, 0.0];
    let cams = vec![
        Camera::look_at([0.0, 0.0, 0.6], target, [0.0, 1.0, 0.0], fov, SIZE, SIZE),
        Camera::look_at([0.6, 0.0, 0.0], target, [0.0, 1.0, 0.0], fov, SIZE, SIZE),
        Camera::look_at([0.0, 0.4, -0.45], target, [0.0, 1.0, 0.0], fov, SIZE, SIZE),
    ];
    Scene {
        mesh,
        regions,
        cams,
    }
}

fn silhouette(mesh: &TriMesh, cam: &Camera) -> Vec<u8> {
    let opts = RenderOptions {
        want_normals: false,
        want_uv: false,
        ..RenderOptions::default()
    };
    CpuRenderer.render(mesh, cam, &opts).unwrap().silhouette
}

/// Gerçek (hedef) ofset: arka-üst saç hacmi, yüz bölgesinde 0.
fn true_offsets(s: &Scene, peak: f64) -> Vec<f64> {
    let face = s.regions.mask("face").unwrap();
    let scalp = s.regions.mask("scalp").unwrap();
    let (min, max) = s.mesh.bounding_box().unwrap();
    let cz = 0.5 * (min[2] + max[2]);
    let y0 = s.regions.sets["scalp"]
        .iter()
        .map(|&v| s.mesh.positions[v as usize][1])
        .fold(f64::INFINITY, f64::min);
    s.mesh
        .positions
        .iter()
        .enumerate()
        .map(|(v, p)| {
            if face[v] || !scalp[v] {
                return 0.0;
            }
            let t = ((p[1] - y0) / (max[1] - y0)).clamp(0.0, 1.0);
            let back = ((cz - p[2]) / (0.5 * (cz - min[2]))).clamp(0.0, 1.0);
            peak * (0.3 + 0.7 * t) * back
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

fn xor_count(a: &[u8], b: &[u8]) -> usize {
    a.iter()
        .zip(b)
        .filter(|(x, y)| (**x != 0) != (**y != 0))
        .count()
}

#[test]
fn hair_target_reduces_silhouette_error() {
    let s = scene();
    let truth = true_offsets(&s, 0.015);
    let hairy = displaced(&s.mesh, &truth);
    let masks: Vec<Vec<u8>> = s.cams.iter().map(|c| silhouette(&hairy, c)).collect();
    let views: Vec<HairView> = s
        .cams
        .iter()
        .zip(&masks)
        .map(|(camera, silhouette)| HairView { camera, silhouette })
        .collect();
    let res = fit_hair_volume(&s.mesh, &s.regions, &views, &HairConfig::default()).unwrap();

    let reduction = 1.0 - res.silhouette_rms_after_px / res.silhouette_rms_before_px;
    println!(
        "rms before {:.3} px after {:.3} px reduction {:.1} %",
        res.silhouette_rms_before_px,
        res.silhouette_rms_after_px,
        100.0 * reduction
    );
    assert!(reduction >= 0.6, "rms azalma {reduction}");
    assert_eq!(res.face_max_displacement_m, 0.0);
    let cfg = HairConfig::default();
    assert!(
        res.offsets
            .iter()
            .all(|&h| (0.0..=cfg.max_offset_m).contains(&h))
    );
    let face = s.regions.mask("face").unwrap();
    assert!(res.offsets.iter().zip(&face).all(|(h, f)| !f || *h == 0.0));

    // Bağımsız ölçüt: piksel silüet farkı (XOR) azalır.
    let fitted = TriMesh {
        positions: res.vertices.clone(),
        ..s.mesh.clone()
    };
    let (mut before, mut after) = (0, 0);
    for (cam, mask) in s.cams.iter().zip(&masks) {
        before += xor_count(&silhouette(&s.mesh, cam), mask);
        after += xor_count(&silhouette(&fitted, cam), mask);
    }
    println!("xor before {before} after {after}");
    assert!(after * 2 <= before, "xor {before} -> {after}");

    // Gerçek ofsete ortalama hata: yalnız silüette görünen (kontur) bölgede
    // anlamlı; saç bölgesi ofsetli köşelerde raporlanır.
    let hair_vertices: Vec<usize> = (0..truth.len()).filter(|&v| truth[v] > 0.0).collect();
    let mae: f64 = hair_vertices
        .iter()
        .map(|&v| (res.offsets[v] - truth[v]).abs())
        .sum::<f64>()
        / hair_vertices.len() as f64;
    let mean_truth: f64 =
        hair_vertices.iter().map(|&v| truth[v]).sum::<f64>() / hair_vertices.len() as f64;
    println!(
        "mean |h - h_true| = {:.2} mm (mean true {:.2} mm)",
        mae * 1e3,
        mean_truth * 1e3
    );
    assert!(mae < mean_truth, "ofset hatası gerçek ofsetten büyük");
}

#[test]
fn bald_target_keeps_offsets_near_zero() {
    let s = scene();
    let masks: Vec<Vec<u8>> = s.cams.iter().map(|c| silhouette(&s.mesh, c)).collect();
    let views: Vec<HairView> = s
        .cams
        .iter()
        .zip(&masks)
        .map(|(camera, silhouette)| HairView { camera, silhouette })
        .collect();
    let res = fit_hair_volume(&s.mesh, &s.regions, &views, &HairConfig::default()).unwrap();
    let max = res.offsets.iter().cloned().fold(0.0, f64::max);
    println!("bald max offset {:.3} mm", max * 1e3);
    assert!(max < 1e-3, "saçsız hedefte ofset {max}");
    assert_eq!(res.face_max_displacement_m, 0.0);
}

#[test]
fn silhouette_jacobian_matches_central_difference() {
    let s = scene();
    // Düz kenarlı (dikdörtgen) maske: DT parçalı doğrusal.
    let mut mask = vec![0u8; (SIZE * SIZE) as usize];
    for y in 60..320 {
        for x in 70..300 {
            mask[(y * SIZE + x) as usize] = 1;
        }
    }
    let field = DistanceField::new(&mask, SIZE, SIZE).unwrap();
    let cam = &s.cams[0];
    let normals = s.mesh.compute_vertex_normals();
    let mut checked = 0;
    for v in (0..s.mesh.vertex_count()).step_by(7) {
        let (p, n) = (s.mesh.positions[v], normals[v]);
        let Some(r) = vertex_residual(cam, &field, p, n, 0.004) else {
            continue;
        };
        if r.value < 3.0 || r.derivative.abs() < 1.0 {
            continue;
        }
        let eps = 1e-6;
        let (Some(a), Some(b)) = (
            vertex_residual(cam, &field, p, n, 0.004 + eps),
            vertex_residual(cam, &field, p, n, 0.004 - eps),
        ) else {
            continue;
        };
        let fd = (a.value - b.value) / (2.0 * eps);
        let rel = (fd - r.derivative).abs() / r.derivative.abs();
        assert!(
            rel < 1e-4,
            "köşe {v}: fd {fd} analitik {} rel {rel}",
            r.derivative
        );
        checked += 1;
    }
    println!("jacobian checked {checked} vertices");
    assert!(checked >= 5, "yetersiz doğrulanan köşe: {checked}");
}

#[test]
fn invalid_inputs_error() {
    let s = scene();
    let mask = silhouette(&s.mesh, &s.cams[0]);
    let cfg = HairConfig::default();

    assert!(matches!(
        fit_hair_volume(&s.mesh, &s.regions, &[], &cfg),
        Err(RefineError::NoViews)
    ));

    let short = vec![0u8; 10];
    let bad = [HairView {
        camera: &s.cams[0],
        silhouette: &short,
    }];
    assert!(matches!(
        fit_hair_volume(&s.mesh, &s.regions, &bad, &cfg),
        Err(RefineError::MaskSize { .. })
    ));

    let mut no_scalp = s.regions.clone();
    no_scalp.sets.remove("scalp");
    let ok = [HairView {
        camera: &s.cams[0],
        silhouette: &mask,
    }];
    assert!(matches!(
        fit_hair_volume(&s.mesh, &no_scalp, &ok, &cfg),
        Err(RefineError::NoScalp(_))
    ));

    let empty = vec![0u8; (SIZE * SIZE) as usize];
    let blank = [HairView {
        camera: &s.cams[0],
        silhouette: &empty,
    }];
    assert!(matches!(
        fit_hair_volume(&s.mesh, &s.regions, &blank, &cfg),
        Err(RefineError::NoBoundary { .. })
    ));
}
