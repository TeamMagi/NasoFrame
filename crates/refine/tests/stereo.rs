//! Plane-sweep stereo testleri: dokulu sentetik kafa, 12 kareli ±40° yay (CPU).

use std::f64::consts::PI;
use std::sync::OnceLock;
use std::time::Instant;

use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::cylindrical_uv_split;
use naso_mesh::TriMesh;
use naso_mesh::registration::{ClosestPointIndex, NicpConfig};
use naso_mesh::subdivide::subdivide_region;
use naso_refine::RefineError;
use naso_refine::recon::{
    CpuPlaneSweep, DepthEstimator, DepthMap, ReconConfig, StereoConfig, StereoFrame,
    consistency_filter, estimate_all, reconstruct_from_images, select_neighbors,
};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

const SIZE: u32 = 256;
const N_FRAMES: usize = 12;
const REF: usize = 5;
/// Düşük dokulu yama merkezi ve yarı boyutları (uv).
const PATCH_V: f64 = 0.35;
const PATCH_HU: f64 = 0.05;
const PATCH_HV: f64 = 0.06;
const PATCH_MARGIN: f64 = 0.03;

// ---------------------------------------------------------------- yardımcılar

struct Lcg(u64);
impl Lcg {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        (-2.0 * self.unit().ln()).sqrt() * (2.0 * PI * self.unit()).cos()
    }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn hash01(i: i64, j: i64, seed: u64) -> f64 {
    let mut h = (i as u64)
        .wrapping_mul(0x9E37_79B9_7F4A_7C15)
        .wrapping_add((j as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F))
        .wrapping_add(seed.wrapping_mul(0x1656_67B1_9E37_79F9));
    h ^= h >> 29;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 32;
    (h >> 11) as f64 / (1u64 << 53) as f64
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn value_noise(x: f64, y: f64, seed: u64) -> f64 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (smooth(x - xi), smooth(y - yi));
    let (xi, yi) = (xi as i64, yi as i64);
    let a = hash01(xi, yi, seed) * (1.0 - fx) + hash01(xi + 1, yi, seed) * fx;
    let b = hash01(xi, yi + 1, seed) * (1.0 - fx) + hash01(xi + 1, yi + 1, seed) * fx;
    a * (1.0 - fy) + b * fy
}

/// Deri benzeri, eşleşebilir desen (uv'den) ve düşük dokulu yama.
fn pattern(u: f64, v: f64) -> f64 {
    let tex = 0.5
        + 0.55 * (value_noise(u * 70.0, v * 45.0, 1) - 0.5)
        + 0.35 * (value_noise(u * 150.0 + 3.0, v * 95.0 + 5.0, 2) - 0.5)
        + 0.06 * (2.0 * PI * (u * 90.0 + v * 30.0)).sin();
    let du = (u - 0.5).abs() - PATCH_HU;
    let dv = (v - PATCH_V).abs() - PATCH_HV;
    let w = smooth((du.max(dv) / PATCH_MARGIN).clamp(0.0, 1.0));
    0.5 + (tex - 0.5) * w
}

/// Yama çekirdeği (ölçüm bölgesi): pencere yayılımı kadar içeride.
fn in_patch_core(uv: [f32; 2]) -> bool {
    let (u, v) = (uv[0] as f64, uv[1] as f64);
    (u - 0.5).abs() < PATCH_HU - 0.02 && (v - PATCH_V).abs() < PATCH_HV - 0.02
}

/// Yama ve geçiş bölgesi (doğruluk maskesinden dışlanır).
fn near_patch(uv: [f32; 2]) -> bool {
    let (u, v) = (uv[0] as f64, uv[1] as f64);
    (u - 0.5).abs() < PATCH_HU + PATCH_MARGIN + 0.02
        && (v - PATCH_V).abs() < PATCH_HV + PATCH_MARGIN + 0.02
}

struct Fixture {
    /// Detaysız yoğun mesh (öncül); uv'siz, dikişsiz.
    prior: TriMesh,
    /// "Gerçek kafa" (detaylı, uv'li).
    truth: TriMesh,
    cams: Vec<Camera>,
    images: Vec<Vec<f32>>,
    raw: Vec<DepthMap>,
    /// Ham haritaların süzgeçlenmiş hali.
    filtered: Vec<DepthMap>,
    estimate_time: std::time::Duration,
}

fn frames<'a>(f: &'a Fixture) -> Vec<StereoFrame<'a>> {
    f.cams
        .iter()
        .zip(&f.images)
        .map(|(c, i)| StereoFrame {
            camera: c.clone(),
            image: i,
        })
        .collect()
}

fn test_cfg() -> StereoConfig {
    if cfg!(debug_assertions) {
        StereoConfig {
            step_m: 0.001,
            window: 5,
            neighbors: 3,
            ..StereoConfig::default()
        }
    } else {
        StereoConfig::default()
    }
}

fn build_scene() -> (TriMesh, TriMesh, Vec<Camera>, Vec<Vec<f32>>) {
    let base = tiny_model(42).template_mesh();
    let all = vec![true; base.face_count()];
    let dense = subdivide_region(&base, &all, 2, false).unwrap().mesh;
    let normals = dense.compute_vertex_normals();
    let split = cylindrical_uv_split(&dense);

    // Gerçek kafa: burunda 2 mm tümsek + yanakta dalga (şekil uzayı dışı).
    let nose = *dense
        .positions
        .iter()
        .max_by(|a, b| a[2].total_cmp(&b[2]))
        .unwrap();
    let mut truth = split.mesh.clone();
    for (i, p) in truth.positions.iter_mut().enumerate() {
        let s = split.source_vertex[i] as usize;
        let n = normals[s];
        let bump = 0.002 * (-dist(*p, nose).powi(2) / (2.0 * 0.012_f64.powi(2))).exp();
        let front = (p[2] / 0.03).clamp(0.0, 1.0);
        let cheek = ((p[0].abs() - 0.01) / 0.02).clamp(0.0, 1.0);
        let wave = 0.003
            * front
            * cheek
            * (2.0 * PI * p[1] / 0.03 + 3.0 * p[0]).sin()
            * (2.0 * PI * p[0] / 0.04).cos();
        for a in 0..3 {
            p[a] += (bump + wave) * n[a];
        }
    }
    truth.normals = None;

    let (lo, hi) = dense.bounding_box().unwrap();
    let c = [
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2]),
    ];
    let cams: Vec<Camera> = (0..N_FRAMES)
        .map(|k| {
            let a = (-40.0 + 80.0 * k as f64 / (N_FRAMES - 1) as f64).to_radians();
            let eye = [c[0] + 0.45 * a.sin(), c[1], c[2] + 0.45 * a.cos()];
            Camera::look_at(eye, c, [0.0, 1.0, 0.0], 0.62, SIZE, SIZE)
        })
        .collect();

    let light = {
        let l = [0.3_f64, 0.5, 0.8];
        let n = (l[0] * l[0] + l[1] * l[1] + l[2] * l[2]).sqrt();
        [l[0] / n, l[1] / n, l[2] / n]
    };
    let opts = RenderOptions::default();
    let images = cams
        .iter()
        .enumerate()
        .map(|(k, cam)| {
            let out = CpuRenderer.render(&truth, cam, &opts).unwrap();
            let (uvs, nrm) = (out.uv.as_ref().unwrap(), out.normal.as_ref().unwrap());
            let mut rng = Lcg(1000 + k as u64);
            (0..out.depth.len())
                .map(|i| {
                    let base = if out.face_id[i] == u32::MAX {
                        0.1
                    } else {
                        let n = nrm[i];
                        let r = &cam.rotation;
                        let nw: [f64; 3] = std::array::from_fn(|a| {
                            r[0][a] * n[0] as f64 + r[1][a] * n[1] as f64 + r[2][a] * n[2] as f64
                        });
                        let lam = (nw[0] * light[0] + nw[1] * light[1] + nw[2] * light[2]).max(0.0);
                        let shade = 0.55 + 0.45 * lam;
                        pattern(uvs[i][0] as f64, uvs[i][1] as f64) * shade
                    };
                    (base + 0.01 * rng.gauss()) as f32
                })
                .collect::<Vec<f32>>()
        })
        .collect();
    (dense, truth, cams, images)
}

fn fixture() -> &'static Fixture {
    static F: OnceLock<Fixture> = OnceLock::new();
    F.get_or_init(|| {
        let t = Instant::now();
        let (prior, truth, cams, images) = build_scene();
        let mut f = Fixture {
            prior,
            truth,
            cams,
            images,
            raw: Vec::new(),
            filtered: Vec::new(),
            estimate_time: Default::default(),
        };
        println!(
            "sahne: {} yüz (öncül), {:.2?}; yapılandırma {:?}",
            f.prior.face_count(),
            t.elapsed(),
            test_cfg()
        );
        let cfg = test_cfg();
        let fr = frames(&f);
        let t = Instant::now();
        let raw: Vec<DepthMap> = (0..N_FRAMES)
            .map(|r| CpuPlaneSweep.estimate(&fr, r, &f.prior, &cfg).unwrap())
            .collect();
        let est_time = t.elapsed();
        let pivot = {
            let (lo, hi) = f.prior.bounding_box().unwrap();
            [
                0.5 * (lo[0] + hi[0]),
                0.5 * (lo[1] + hi[1]),
                0.5 * (lo[2] + hi[2]),
            ]
        };
        let nbrs: Vec<Vec<usize>> = (0..N_FRAMES)
            .map(|r| select_neighbors(&fr, r, cfg.neighbors, pivot))
            .collect();
        let filtered = consistency_filter(&fr, &raw, &nbrs, &cfg).unwrap();
        drop(fr);
        f.raw = raw;
        f.filtered = filtered;
        f.estimate_time = est_time;
        f
    })
}

/// Referans karede doğruluk ölçümü maskesi + gerçek derinlik.
struct Truth {
    depth: Vec<f32>,
    mask: Vec<bool>,
    patch: Vec<bool>,
}

fn truth_at(f: &Fixture, r: usize) -> Truth {
    let cam = &f.cams[r];
    let out = CpuRenderer
        .render(&f.truth, cam, &RenderOptions::default())
        .unwrap();
    let (w, h) = (SIZE as usize, SIZE as usize);
    let uvs = out.uv.as_ref().unwrap();
    let nrm = out.normal.as_ref().unwrap();
    let mut mask = vec![false; w * h];
    let mut patch = vec![false; w * h];
    let eroded = |x: usize, y: usize| {
        (y.saturating_sub(5)..=(y + 5).min(h - 1)).all(|yy| {
            (x.saturating_sub(5)..=(x + 5).min(w - 1))
                .all(|xx| out.face_id[yy * w + xx] != u32::MAX)
        })
    };
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if out.face_id[i] == u32::MAX || !eroded(x, y) {
                continue;
            }
            let uv = uvs[i];
            patch[i] = in_patch_core(uv) && -nrm[i][2] > 0.5;
            mask[i] = (0.3..0.7).contains(&uv[0]) && -nrm[i][2] > 0.5 && !near_patch(uv);
        }
    }
    Truth {
        depth: out.depth,
        mask,
        patch,
    }
}

/// Maske içinde (geçerli oran, hatalar mm sıralı).
fn errors(map: &DepthMap, t: &Truth) -> (f64, Vec<f64>) {
    let (mut total, mut errs) = (0usize, Vec::new());
    for i in 0..map.depth.len() {
        if !t.mask[i] {
            continue;
        }
        total += 1;
        if map.depth[i].is_finite() {
            errs.push(((map.depth[i] - t.depth[i]) as f64 * 1e3).abs());
        }
    }
    errs.sort_by(|a, b| a.total_cmp(b));
    (errs.len() as f64 / total as f64, errs)
}

fn pct(sorted: &[f64], q: f64) -> f64 {
    sorted[((sorted.len() - 1) as f64 * q) as usize]
}

// ---------------------------------------------------------------- testler

#[test]
fn reference_frame_depth_is_accurate() {
    let f = fixture();
    let t = truth_at(f, REF);
    let (valid, errs) = errors(&f.raw[REF], &t);
    let (med, p90, p95) = (pct(&errs, 0.5), pct(&errs, 0.9), pct(&errs, 0.95));
    println!(
        "referans {REF}: geçerli {:.1}%, hata medyan {med:.3} mm, p90 {p90:.3} mm, p95 {p95:.3} mm; \
         12 kare tahmin süresi {:.2?} (kare başı {:.2?})",
        valid * 100.0,
        f.estimate_time,
        f.estimate_time / N_FRAMES as u32
    );
    assert!(valid >= 0.5, "geçerli oran {valid}");
    assert!(med < 0.5, "medyan {med} mm");
    assert!(p90 < 1.5, "p90 {p90} mm");
}

#[test]
fn low_texture_patch_has_no_depth() {
    let f = fixture();
    let t = truth_at(f, REF);
    let total = t.patch.iter().filter(|&&p| p).count();
    assert!(total > 30, "yama piksel sayısı {total}");
    let none = (0..t.patch.len())
        .filter(|&i| t.patch[i] && !f.raw[REF].depth[i].is_finite())
        .count();
    let frac = none as f64 / total as f64;
    println!(
        "düşük doku yaması: {total} piksel, derinliksiz oran {:.1}%",
        frac * 100.0
    );
    assert!(frac >= 0.9, "derinliksiz oran {frac}");
}

#[test]
fn consistency_filter_reduces_outliers() {
    let f = fixture();
    // Gerçek veri: süzgeç hiçbir ölçütte kötüleşme getirmemeli.
    for r in [3usize, REF, 8] {
        let t = truth_at(f, r);
        let (v_raw, e_raw) = errors(&f.raw[r], &t);
        let (v_flt, e_flt) = errors(&f.filtered[r], &t);
        let (p95_raw, p95_flt) = (pct(&e_raw, 0.95), pct(&e_flt, 0.95));
        let out_raw = e_raw.iter().filter(|&&e| e > 2.0).count() as f64 / e_raw.len() as f64;
        let out_flt = e_flt.iter().filter(|&&e| e > 2.0).count() as f64 / e_flt.len() as f64;
        println!(
            "kare {r}: süzgeçsiz geçerli {:.1}% p95 {p95_raw:.3} mm (>2mm {:.2}%);              süzgeçli geçerli {:.1}% p95 {p95_flt:.3} mm (>2mm {:.2}%)",
            v_raw * 100.0,
            out_raw * 100.0,
            v_flt * 100.0,
            out_flt * 100.0
        );
        assert!(p95_flt <= p95_raw, "kare {r}: p95 arttı");
        assert!(out_flt <= out_raw, "kare {r}: aykırı oranı arttı");
        assert!(
            v_flt >= 0.9 * v_raw,
            "kare {r}: süzgeç çok fazla eledi ({v_flt})"
        );
    }

    // Enjekte aykırılar: referans haritanın %3'ü +8 mm bozulur; komşular temiz.
    let cfg = test_cfg();
    let fr = frames(f);
    let (lo, hi) = f.prior.bounding_box().unwrap();
    let c = [
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2]),
    ];
    let nbrs: Vec<Vec<usize>> = (0..N_FRAMES)
        .map(|r| select_neighbors(&fr, r, cfg.neighbors, c))
        .collect();
    let mut maps = f.raw.clone();
    let mut rng = Lcg(5);
    let mut bad = vec![false; maps[REF].depth.len()];
    for (i, d) in maps[REF].depth.iter_mut().enumerate() {
        if d.is_finite() && rng.unit() < 0.03 {
            *d += 0.008;
            bad[i] = true;
        }
    }
    let flt = consistency_filter(&fr, &maps, &nbrs, &cfg).unwrap();
    let t = truth_at(f, REF);
    let n_bad = (0..bad.len()).filter(|&i| bad[i] && t.mask[i]).count();
    let removed = (0..bad.len())
        .filter(|&i| bad[i] && t.mask[i] && !flt[REF].depth[i].is_finite())
        .count();
    let clean_total = (0..bad.len())
        .filter(|&i| !bad[i] && t.mask[i] && f.raw[REF].depth[i].is_finite())
        .count();
    let clean_kept = (0..bad.len())
        .filter(|&i| !bad[i] && t.mask[i] && flt[REF].depth[i].is_finite())
        .count();
    let (_, e_bad) = errors(&maps[REF], &t);
    let (_, e_flt) = errors(&flt[REF], &t);
    println!(
        "enjekte aykırı: {n_bad} piksel, elenen {:.1}%; temiz korunan {:.1}%; p95 {:.3} -> {:.3} mm",
        100.0 * removed as f64 / n_bad as f64,
        100.0 * clean_kept as f64 / clean_total as f64,
        pct(&e_bad, 0.95),
        pct(&e_flt, 0.95)
    );
    assert!(removed as f64 >= 0.9 * n_bad as f64);
    assert!(clean_kept as f64 >= 0.95 * clean_total as f64);
    assert!(pct(&e_flt, 0.95) < pct(&e_bad, 0.95));
}

#[test]
fn end_to_end_registration_beats_prior() {
    let f = fixture();
    let fr = frames(f);
    let cfg = test_cfg();
    let recon_cfg = ReconConfig {
        voxel_size: 0.001,
        truncation: 0.004,
        bbox_margin: 0.02,
        smooth_iters: 1,
        nicp: NicpConfig {
            stiffness: vec![50.0, 20.0, 5.0, 2.0, 0.8, 0.3, 0.1],
            max_distance: Some(0.03),
            ..NicpConfig::default()
        },
    };
    let t = Instant::now();
    let (res, maps) = reconstruct_from_images(&f.prior, &[], &fr, &cfg, &recon_cfg).unwrap();
    let elapsed = t.elapsed();
    assert_eq!(maps.len(), N_FRAMES);
    assert_eq!(res.registered.len(), f.prior.vertex_count());

    let normals = f.prior.compute_vertex_normals();
    let truth_index = ClosestPointIndex::new(&f.truth);
    let eval: Vec<usize> = (0..f.prior.vertex_count())
        .filter(|&v| normals[v][2] > 0.6)
        .collect();
    let mean_d = |pts: &[[f64; 3]]| -> f64 {
        eval.iter()
            .map(|&v| truth_index.closest(pts[v]).unwrap().distance)
            .sum::<f64>()
            / eval.len() as f64
    };
    let before = mean_d(&f.prior.positions);
    let after = mean_d(&res.registered);
    let reduction = 1.0 - after / before;

    let reg = TriMesh::new(res.registered.clone(), f.prior.faces.clone()).unwrap();
    let (n0, n1) = (f.prior.face_normals(), reg.face_normals());
    let kept = n0
        .iter()
        .zip(&n1)
        .filter(|(a, b)| (0..3).map(|i| a[i] * b[i]).sum::<f64>() > 0.0)
        .count() as f64
        / n0.len() as f64;
    let valid: f64 = maps
        .iter()
        .map(|m| m.depth.iter().filter(|d| d.is_finite()).count() as f64)
        .sum::<f64>()
        / (N_FRAMES * (SIZE * SIZE) as usize) as f64;
    println!(
        "uçtan uca: ön köşe {}/{}; öncül->gerçek ort {:.3} mm, kayıt sonrası {:.3} mm (azalma {:.1}%); \
         normal korunumu {:.4}; füzyon ağı {} köşe; nicp rms {:.3} mm inlier {:.3}; \
         süzgeçli geçerli piksel oranı {:.1}%; süre {elapsed:.2?}",
        eval.len(),
        f.prior.vertex_count(),
        before * 1e3,
        after * 1e3,
        reduction * 100.0,
        kept,
        res.fused.vertex_count(),
        res.nicp_rms_m * 1e3,
        res.nicp_inlier_ratio,
        valid * 100.0
    );
    assert!(reduction >= 0.4, "azalma {reduction}");
    assert!(kept >= 0.99, "normal korunumu {kept}");
}

#[test]
fn neighbor_selection_uses_5_to_30_degrees() {
    let f = fixture();
    let fr = frames(f);
    let pivot = [0.0, 0.0, 0.0];
    let _ = pivot;
    let (lo, hi) = f.prior.bounding_box().unwrap();
    let c = [
        0.5 * (lo[0] + hi[0]),
        0.5 * (lo[1] + hi[1]),
        0.5 * (lo[2] + hi[2]),
    ];
    // Kareler arası ≈7.27°: komşular ±1 (7.3°), ±2 (14.5°), ±3 (21.8°), ±4 (29.1°).
    let n = select_neighbors(&fr, REF, 4, c);
    assert_eq!(n.len(), 4);
    let mut s = n.clone();
    s.sort();
    assert_eq!(s, vec![REF - 2, REF - 1, REF + 1, REF + 2]);
    let all = select_neighbors(&fr, REF, 20, c);
    assert_eq!(all.len(), 8, "{all:?}");
    assert!(!all.contains(&REF));
    // Kenar karede yalnız bir taraf var.
    let edge = select_neighbors(&fr, 0, 20, c);
    assert_eq!(edge, vec![1, 2, 3, 4]);
}

#[test]
fn invalid_inputs_are_rejected() {
    let f = fixture();
    let fr = frames(f);
    let cfg = test_cfg();

    // Referans indeksi.
    assert!(matches!(
        CpuPlaneSweep.estimate(&fr, N_FRAMES, &f.prior, &cfg),
        Err(RefineError::ReferenceIndex { .. })
    ));
    // Tek kare: komşu yok.
    assert!(matches!(
        CpuPlaneSweep.estimate(&fr[..1], 0, &f.prior, &cfg),
        Err(RefineError::NoNeighbors { .. })
    ));
    assert!(matches!(
        estimate_all(&CpuPlaneSweep, &fr[..1], &f.prior, &cfg),
        Err(RefineError::NoNeighbors { .. })
    ));
    // Hiç kare.
    assert!(matches!(
        estimate_all(&CpuPlaneSweep, &[], &f.prior, &cfg),
        Err(RefineError::NoViews)
    ));
    // Görüntü boyutu.
    let mut bad = fr.clone();
    bad[2].image = &f.images[2][..100];
    assert!(matches!(
        CpuPlaneSweep.estimate(&bad, REF, &f.prior, &cfg),
        Err(RefineError::ImageSize { view: 2, .. })
    ));
    assert!(matches!(
        estimate_all(&CpuPlaneSweep, &bad, &f.prior, &cfg),
        Err(RefineError::ImageSize { view: 2, .. })
    ));
    // Yapılandırma.
    for broken in [
        StereoConfig {
            window: 4,
            ..cfg.clone()
        },
        StereoConfig {
            band_m: 0.0,
            ..cfg.clone()
        },
        StereoConfig {
            step_m: 0.1,
            ..cfg.clone()
        },
        StereoConfig {
            neighbors: 0,
            ..cfg.clone()
        },
    ] {
        assert!(matches!(
            CpuPlaneSweep.estimate(&fr, REF, &f.prior, &broken),
            Err(RefineError::InvalidConfig(_))
        ));
    }
    // reconstruct_from_images hataları iletir.
    assert!(matches!(
        reconstruct_from_images(&f.prior, &[], &fr[..1], &cfg, &ReconConfig::default()),
        Err(RefineError::NoNeighbors { .. })
    ));
}
