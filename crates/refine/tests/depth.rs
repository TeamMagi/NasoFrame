//! Derinlik tabanlı detay testleri (sentetik veri; `tiny_model(42)` + tek seviye yoğunlaştırma).

use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{RegionSpec, Regions, regions_from_geometry};
use naso_mesh::TriMesh;
use naso_mesh::subdivide::subdivide_region;
use naso_refine::{
    DepthDetailConfig, DepthKind, DepthObservation, RefineError, align_depth, depth_residual,
    refine_with_depth,
};
use naso_render::{Camera, CpuRenderer, RenderOptions, RenderOutput, Renderer};

const SIZE: u32 = 512;

struct Scene {
    mesh: TriMesh,
    regions: Regions,
    cams: Vec<Camera>,
}

fn scene() -> Scene {
    let base = tiny_model(42).template_mesh();
    let regions = regions_from_geometry(&base, &RegionSpec::synthetic_default(&base));
    let face = regions.face_mask(&base, "face").unwrap();
    let mesh = subdivide_region(&base, &face, 1, false).unwrap().mesh;
    let regions = regions_from_geometry(&mesh, &RegionSpec::synthetic_default(&mesh));
    let target = [0.0, 0.0, 0.0];
    let fov = 0.5;
    let cams = vec![
        Camera::look_at([0.0, 0.0, 0.6], target, [0.0, 1.0, 0.0], fov, SIZE, SIZE),
        Camera::look_at([0.35, 0.05, 0.5], target, [0.0, 1.0, 0.0], fov, SIZE, SIZE),
        Camera::look_at([-0.35, 0.05, 0.5], target, [0.0, 1.0, 0.0], fov, SIZE, SIZE),
    ];
    Scene {
        mesh,
        regions,
        cams,
    }
}

fn render(mesh: &TriMesh, cam: &Camera) -> RenderOutput {
    let opts = RenderOptions {
        want_normals: false,
        want_uv: false,
        ..RenderOptions::default()
    };
    CpuRenderer.render(mesh, cam, &opts).unwrap()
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

/// Serbest küme (face − scalp − gözler) maskesi.
fn free_mask(s: &Scene) -> Vec<bool> {
    let mut m = s.regions.mask("face").unwrap();
    for name in ["scalp", "left_eye", "right_eye"] {
        let other = s.regions.mask(name).unwrap();
        for (a, b) in m.iter_mut().zip(other) {
            *a &= !b;
        }
    }
    m
}

/// Yanaklarda ±amp sinüs dalgası (yüz ön yarısında kenara doğru sönümlü).
fn true_offsets(s: &Scene, amp: f64) -> Vec<f64> {
    let free = free_mask(s);
    let (min, max) = s.mesh.bounding_box().unwrap();
    let cz = 0.5 * (min[2] + max[2]);
    s.mesh
        .positions
        .iter()
        .enumerate()
        .map(|(v, p)| {
            if !free[v] {
                return 0.0;
            }
            let taper = ((p[2] - cz) / 0.03).clamp(0.0, 1.0);
            let wave = (2.0 * std::f64::consts::PI * p[0] / 0.06).sin()
                * (2.0 * std::f64::consts::PI * p[1] / 0.05).cos();
            amp * taper * wave
        })
        .collect()
}

/// Ağ çıktısı taklidi: `d = (z − 0.3)/0.7` veya `d = 2.5/z − 1`; arka plan 0.
fn network_map(mesh: &TriMesh, cam: &Camera, kind: DepthKind) -> Vec<f32> {
    render(mesh, cam)
        .depth
        .iter()
        .map(|&z| {
            if !z.is_finite() {
                return 0.0;
            }
            let z = f64::from(z);
            match kind {
                DepthKind::Depth => ((z - 0.3) / 0.7) as f32,
                DepthKind::InverseDepth => (2.5 / z - 1.0) as f32,
            }
        })
        .collect()
}

fn cfg() -> DepthDetailConfig {
    DepthDetailConfig::default()
}

fn rel(a: f64, b: f64) -> f64 {
    (a - b).abs() / b.abs()
}

#[test]
fn align_exact_noise_free() {
    let s = scene();
    let cam = &s.cams[0];
    let out = render(&s.mesh, cam);
    let c = DepthDetailConfig {
        huber_m: None,
        ..cfg()
    };

    // Ölçek/kaydırma f32'de tam gösterilebilir: d = 2z − 1  =>  z = 0.5 d + 0.5.
    let exact: Vec<f32> = out
        .depth
        .iter()
        .map(|&z| if z.is_finite() { 2.0 * z - 1.0 } else { 0.0 })
        .collect();
    let obs = DepthObservation {
        camera: cam,
        values: &exact,
        kind: DepthKind::Depth,
        confidence: None,
    };
    let al = align_depth(&s.mesh, &obs, &c).unwrap();
    println!(
        "depth exact: a {:.15} b {:.15} rms {:.3e} n {}",
        al.a, al.b, al.rms_m, al.used_pixels
    );
    assert!(rel(al.a, 0.5) < 1e-9 && rel(al.b, 0.5) < 1e-9);

    // Spec'teki taklitler (f32 yuvarlama ~1e-7 → göreli 1e-6).
    let d = network_map(&s.mesh, cam, DepthKind::Depth);
    let obs = DepthObservation { values: &d, ..obs };
    let al = align_depth(&s.mesh, &obs, &c).unwrap();
    println!(
        "depth (z-0.3)/0.7: a {:.9} b {:.9} (beklenen 0.7, 0.3) rms {:.3e}",
        al.a, al.b, al.rms_m
    );
    assert!(rel(al.a, 0.7) < 1e-6 && rel(al.b, 0.3) < 1e-6);

    let d = network_map(&s.mesh, cam, DepthKind::InverseDepth);
    let obs = DepthObservation {
        values: &d,
        kind: DepthKind::InverseDepth,
        ..obs
    };
    let al = align_depth(&s.mesh, &obs, &c).unwrap();
    println!(
        "inverse 2.5/z-1: a {:.9} b {:.9} (beklenen 0.4, 0.4) rms {:.3e}",
        al.a, al.b, al.rms_m
    );
    assert!(rel(al.a, 0.4) < 1e-6 && rel(al.b, 0.4) < 1e-6);
}

#[test]
fn align_robust_to_outliers() {
    let s = scene();
    let cam = &s.cams[0];
    let mut state = 12345u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as f64 / (1u64 << 31) as f64
    };
    for kind in [DepthKind::Depth, DepthKind::InverseDepth] {
        let mut d = network_map(&s.mesh, cam, kind);
        let (max_d, min_d) = (
            d.iter().cloned().fold(f32::MIN, f32::max),
            d.iter()
                .cloned()
                .filter(|&v| v != 0.0)
                .fold(f32::MAX, f32::min),
        );
        for v in d.iter_mut().filter(|v| **v != 0.0) {
            if next() < 0.10 {
                *v = min_d + (next() as f32) * (max_d - min_d);
            }
        }
        let (ea, eb) = match kind {
            DepthKind::Depth => (0.7, 0.3),
            DepthKind::InverseDepth => (0.4, 0.4),
        };
        let obs = DepthObservation {
            camera: cam,
            values: &d,
            kind,
            confidence: None,
        };
        let plain = align_depth(
            &s.mesh,
            &obs,
            &DepthDetailConfig {
                huber_m: None,
                ..cfg()
            },
        )
        .unwrap();
        let robust = align_depth(&s.mesh, &obs, &cfg()).unwrap();
        println!(
            "{kind:?} %10 aykırı: LS a {:.4} b {:.4} (hata a {:.2e} b {:.2e}) | Huber a {:.5} b {:.5} (hata a {:.2e} b {:.2e}) rms {:.2e}",
            plain.a,
            plain.b,
            rel(plain.a, ea),
            rel(plain.b, eb),
            robust.a,
            robust.b,
            rel(robust.a, ea),
            rel(robust.b, eb),
            robust.rms_m
        );
        assert!(rel(robust.a, ea) < 2e-3 && rel(robust.b, eb) < 2e-3);
        assert!(rel(robust.a, ea) < rel(plain.a, ea));
    }
}

#[test]
fn align_rejects_nonpositive_scale() {
    let s = scene();
    let cam = &s.cams[0];
    let d: Vec<f32> = network_map(&s.mesh, cam, DepthKind::Depth)
        .iter()
        .map(|v| -v)
        .collect();
    let obs = DepthObservation {
        camera: cam,
        values: &d,
        kind: DepthKind::Depth,
        confidence: None,
    };
    let err = align_depth(&s.mesh, &obs, &cfg()).unwrap_err();
    assert!(
        matches!(err, RefineError::InvalidDepthScale { a } if a < 0.0),
        "{err:?}"
    );
}

fn detail_run(
    s: &Scene,
    kind: DepthKind,
    c: &DepthDetailConfig,
) -> (Vec<f64>, naso_refine::DepthDetailResult) {
    let truth = true_offsets(s, 1.0e-3);
    let detailed = displaced(&s.mesh, &truth);
    let maps: Vec<Vec<f32>> = s
        .cams
        .iter()
        .map(|cam| network_map(&detailed, cam, kind))
        .collect();
    let obs: Vec<DepthObservation> = s
        .cams
        .iter()
        .zip(&maps)
        .map(|(camera, values)| DepthObservation {
            camera,
            values,
            kind,
            confidence: None,
        })
        .collect();
    let res = refine_with_depth(&s.mesh, &s.regions, &obs, c).unwrap();
    (truth, res)
}

#[test]
fn refine_recovers_detail() {
    let s = scene();
    let free = free_mask(&s);
    for kind in [DepthKind::Depth, DepthKind::InverseDepth] {
        let c = cfg();
        let t0 = std::time::Instant::now();
        let (truth, res) = detail_run(&s, kind, &c);
        let reduction = 1.0 - res.depth_rms_after_m / res.depth_rms_before_m;
        let (mut err0, mut err1, mut n) = (0.0, 0.0, 0usize);
        for v in 0..truth.len() {
            if free[v] {
                err0 += truth[v].abs();
                err1 += (res.offsets[v] - truth[v]).abs();
                n += 1;
            }
        }
        println!(
            "{kind:?}: rms {:.4} mm -> {:.4} mm (azalma {:.1} %), ort. |h-h*| {:.4} mm (h=0: {:.4} mm), {} serbest, {:.1} s, hizalama {:?}",
            1e3 * res.depth_rms_before_m,
            1e3 * res.depth_rms_after_m,
            100.0 * reduction,
            1e3 * err1 / n as f64,
            1e3 * err0 / n as f64,
            n,
            t0.elapsed().as_secs_f64(),
            res.alignments
                .iter()
                .map(|a| (a.a, a.b))
                .collect::<Vec<_>>()
        );
        assert!(reduction >= 0.6, "rms azalma {reduction}");
        assert!(err1 < 0.6 * err0, "ofset hatası {err1} vs {err0}");
        assert_eq!(res.outside_region_max_displacement_m, 0.0);
        assert!(
            res.offsets
                .iter()
                .all(|h| h.abs() <= c.max_offset_m + 1e-15)
        );
        assert!(res.offsets.iter().zip(&free).all(|(h, f)| *f || *h == 0.0));
        for v in 0..truth.len() {
            if !free[v] {
                assert_eq!(res.vertices[v], s.mesh.positions[v]);
            }
        }
    }
}

#[test]
fn no_detail_gives_zero_offsets() {
    let s = scene();
    let maps: Vec<Vec<f32>> = s
        .cams
        .iter()
        .map(|cam| network_map(&s.mesh, cam, DepthKind::Depth))
        .collect();
    let obs: Vec<DepthObservation> = s
        .cams
        .iter()
        .zip(&maps)
        .map(|(camera, values)| DepthObservation {
            camera,
            values,
            kind: DepthKind::Depth,
            confidence: None,
        })
        .collect();
    let res = refine_with_depth(&s.mesh, &s.regions, &obs, &cfg()).unwrap();
    println!(
        "{:?} {} {}",
        res.alignments, res.depth_rms_before_m, res.depth_rms_after_m
    );
    let max = res.offsets.iter().fold(0.0_f64, |m, h| m.max(h.abs()));
    println!("detaysız: max |h| {:.5} mm", 1e3 * max);
    assert!(max < 1.0e-4, "max |h| {max}");
}

#[test]
fn depth_jacobian_matches_central_difference() {
    let s = scene();
    let cam = &s.cams[1];
    let out = render(&s.mesh, cam);
    let normals = s.mesh.compute_vertex_normals();
    let (mut worst, mut tested) = (0.0_f64, 0);
    for idx in (0..out.face_id.len()).step_by(997) {
        let fid = out.face_id[idx];
        if fid == u32::MAX {
            continue;
        }
        let f = s.mesh.faces[fid as usize];
        let corners = std::array::from_fn(|k| s.mesh.positions[f[k] as usize]);
        let dirs = std::array::from_fn(|k| normals[f[k] as usize]);
        let (px, py) = (idx % SIZE as usize, idx / SIZE as usize);
        let ray = [
            (px as f64 + 0.5 - cam.cx) / cam.fx,
            (py as f64 + 0.5 - cam.cy) / cam.fy,
        ];
        let h0 = [3.0e-4, -2.0e-4, 5.0e-4];
        let target = 0.55;
        let Some(base) = depth_residual(cam, corners, dirs, h0, ray, target) else {
            continue;
        };
        // Model, renderer derinliğiyle uyumlu olmalı (h = 0).
        let zero = depth_residual(cam, corners, dirs, [0.0; 3], ray, 0.0).unwrap();
        assert!((zero.value - f64::from(out.depth[idx])).abs() < 1e-6);
        for k in 0..3 {
            let step = 1.0e-7;
            let (mut hp, mut hm) = (h0, h0);
            hp[k] += step;
            hm[k] -= step;
            let fp = depth_residual(cam, corners, dirs, hp, ray, target)
                .unwrap()
                .value;
            let fm = depth_residual(cam, corners, dirs, hm, ray, target)
                .unwrap()
                .value;
            let num = (fp - fm) / (2.0 * step);
            let scale = base.jacobian.iter().fold(0.0_f64, |m, j| m.max(j.abs()));
            let err = (num - base.jacobian[k]).abs() / scale.max(1e-9);
            worst = worst.max(err);
        }
        tested += 1;
    }
    println!("jacobian: {tested} örnek, en kötü göreli hata {worst:.3e}");
    assert!(tested > 50 && worst < 1e-5);
}

#[test]
fn invalid_inputs_are_errors() {
    let s = scene();
    let cam = &s.cams[0];
    let d = network_map(&s.mesh, cam, DepthKind::Depth);
    let ok = DepthObservation {
        camera: cam,
        values: &d,
        kind: DepthKind::Depth,
        confidence: None,
    };

    // Harita boyutu.
    let short = &d[..d.len() - 1];
    let bad = DepthObservation {
        values: short,
        ..ok
    };
    assert!(matches!(
        refine_with_depth(&s.mesh, &s.regions, &[bad], &cfg()),
        Err(RefineError::DepthMapSize { .. })
    ));
    assert!(matches!(
        align_depth(&s.mesh, &bad, &cfg()),
        Err(RefineError::DepthMapSize { .. })
    ));
    let conf = vec![1.0_f32; 10];
    let bad = DepthObservation {
        confidence: Some(&conf),
        ..ok
    };
    assert!(matches!(
        align_depth(&s.mesh, &bad, &cfg()),
        Err(RefineError::ConfidenceMapSize { .. })
    ));

    // Boş / eksik bölge.
    let mut empty = s.regions.clone();
    empty.sets.insert("face".to_owned(), Vec::new());
    assert!(matches!(
        refine_with_depth(&s.mesh, &empty, &[ok], &cfg()),
        Err(RefineError::EmptyRegion(_))
    ));
    let missing = DepthDetailConfig {
        regions: vec!["yok".to_owned()],
        ..cfg()
    };
    assert!(matches!(
        refine_with_depth(&s.mesh, &s.regions, &[ok], &missing),
        Err(RefineError::EmptyRegion(_))
    ));
    assert!(matches!(
        refine_with_depth(&s.mesh, &s.regions, &[], &cfg()),
        Err(RefineError::NoViews)
    ));

    // Yetersiz ortak piksel: güven hep 0.
    let zero = vec![0.0_f32; d.len()];
    let low = DepthObservation {
        confidence: Some(&zero),
        ..ok
    };
    assert!(matches!(
        align_depth(&s.mesh, &low, &cfg()),
        Err(RefineError::InsufficientDepthPixels { got: 0, .. })
    ));
    assert!(matches!(
        refine_with_depth(&s.mesh, &s.regions, &[low], &cfg()),
        Err(RefineError::InsufficientDepthPixels { .. })
    ));

    // Geçersiz yapılandırma.
    let bad_cfg = DepthDetailConfig { stride: 0, ..cfg() };
    assert!(matches!(
        refine_with_depth(&s.mesh, &s.regions, &[ok], &bad_cfg),
        Err(RefineError::InvalidConfig(_))
    ));
}
