//! Kare başı poz kestirimi testleri (sentetik; hasta verisi yok).

use naso_facemodel::{FaceModel, FaceParams, synthetic::tiny_model};
use naso_fit::LandmarkEmbedding;
use naso_refine::recon::pose::{
    FrameFlag, FrameObservation, PoseConfig, PoseResult, estimate_frame_poses, pose_error,
    reprojection_rms_px,
};
use naso_render::Camera;

const W: u32 = 640;
const H: u32 = 480;
const N_FRAMES: usize = 32;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn uniform(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1u64 << 53) as f64
    }
    fn normal(&mut self) -> f64 {
        let (u, v) = (self.uniform().max(1e-12), self.uniform());
        (-2.0 * u.ln()).sqrt() * (std::f64::consts::TAU * v).cos()
    }
}

struct Fixture {
    model: FaceModel,
    emb: LandmarkEmbedding,
    truth_shape: Vec<f64>,
    cameras: Vec<Camera>,
    vertices: Vec<[f64; 3]>,
    landmarks: Vec<Vec<[f64; 2]>>,
    weights: Vec<Vec<f64>>,
}

/// `expr_boost[k]` verilen karelerde ifade katsayısı büyütülür.
fn fixture(noise_px: f64, expr_boost: &[usize]) -> Fixture {
    let model = tiny_model(3);
    let emb = LandmarkEmbedding::random(&model, 68, 11);
    let mut rng = Rng(5);
    let truth_shape: Vec<f64> = (0..model.shape_count())
        .map(|_| 1.5 * rng.normal())
        .collect();
    let mut cameras = Vec::new();
    let mut landmarks = Vec::new();
    let mut weights = Vec::new();
    let mut vertices = Vec::new();
    for k in 0..N_FRAMES {
        let s = k as f64 / (N_FRAMES - 1) as f64;
        let mut params = FaceParams::zeros(&model);
        params.shape.clone_from(&truth_shape);
        let amp = if expr_boost.contains(&k) { 6.0 } else { 0.3 };
        for (i, e) in params.expression.iter_mut().enumerate() {
            *e = amp * (0.7 * k as f64 + i as f64).sin();
        }
        let verts = model.evaluate(&params).unwrap().vertices;
        let n = verts.len() as f64;
        let c: Vec<f64> = (0..3)
            .map(|a| verts.iter().map(|v| v[a]).sum::<f64>() / n)
            .collect();
        // Yarım çember (±60°) + yavaş baş kıpırdaması (±2° yükseklik, 1 tam salınım, ±1 cm kayma).
        let yaw = (-60.0 + 120.0 * s).to_radians();
        let wobble = (2.0 * s * std::f64::consts::PI).sin();
        let pitch = (2.0 * wobble).to_radians();
        let r = 0.5;
        let eye = [
            c[0] + r * yaw.sin() * pitch.cos(),
            c[1] + r * pitch.sin(),
            c[2] + r * yaw.cos() * pitch.cos(),
        ];
        let target = [c[0] + 0.01 * wobble, c[1], c[2]];
        let cam = Camera::look_at(eye, target, [0.0, 1.0, 0.0], 0.8, W, H);
        let mut cam = cam;
        cam.fx = 1.2 * W as f64;
        cam.fy = cam.fx;
        let pts = emb.positions(&verts);
        let mut lm = Vec::new();
        let mut w = Vec::new();
        for (l, p) in pts.iter().enumerate() {
            let (px, _) = cam.project(*p).unwrap();
            lm.push([
                px[0] + noise_px * rng.normal(),
                px[1] + noise_px * rng.normal(),
            ]);
            let [a, b, cc] = emb.corners[l].map(|i| verts[i as usize]);
            let e1 = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let e2 = [cc[0] - a[0], cc[1] - a[1], cc[2] - a[2]];
            let nrm = [
                e1[1] * e2[2] - e1[2] * e2[1],
                e1[2] * e2[0] - e1[0] * e2[2],
                e1[0] * e2[1] - e1[1] * e2[0],
            ];
            let to_cam = cam.camera_center();
            let d = [to_cam[0] - p[0], to_cam[1] - p[1], to_cam[2] - p[2]];
            let dot = nrm[0] * d[0] + nrm[1] * d[1] + nrm[2] * d[2];
            let nl = (nrm.iter().map(|x| x * x).sum::<f64>()).sqrt();
            let dl = (d.iter().map(|x| x * x).sum::<f64>()).sqrt();
            // Yüz sargı yönü belirsiz: yalnız |cos| büyük ve kameraya dönük olanlar.
            w.push(if dot.abs() / (nl * dl) > 0.35 {
                1.0
            } else {
                0.0
            });
        }
        // Sargı yönü modelden bağımsız tutarlı değilse görünürlüğü mutlak cos ile
        // yaklaşıklamak arka yüzdeki landmark'ları da içerebilir; bunlar
        // modelle uyumlu izdüşürüldüğünden (kendi kendine tutarlı sentetik) zararsızdır.
        cameras.push(cam);
        landmarks.push(lm);
        weights.push(w);
        vertices = verts;
    }
    Fixture {
        model,
        emb,
        truth_shape,
        cameras,
        vertices,
        landmarks,
        weights,
    }
}

fn observations(f: &Fixture) -> Vec<FrameObservation<'_>> {
    (0..f.cameras.len())
        .map(|k| FrameObservation {
            landmarks_2d: &f.landmarks[k],
            landmark_weights: Some(&f.weights[k]),
            intrinsics: (
                f.cameras[k].fx,
                f.cameras[k].fy,
                f.cameras[k].cx,
                f.cameras[k].cy,
            ),
            width: W,
            height: H,
        })
        .collect()
}

fn errors(f: &Fixture, r: &PoseResult) -> (Vec<f64>, Vec<f64>, Vec<f64>) {
    let (mut rot, mut cen, mut rep) = (vec![], vec![], vec![]);
    for (est, truth) in r.frames.iter().zip(&f.cameras) {
        let (a, b) = pose_error(&est.camera, truth);
        rot.push(a);
        cen.push(b);
        rep.push(reprojection_rms_px(&est.camera, truth, &f.vertices));
    }
    (rot, cen, rep)
}

fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(f64::total_cmp);
    s[s.len() / 2]
}

fn run(f: &Fixture, cfg: &PoseConfig) -> PoseResult {
    estimate_frame_poses(&f.model, &f.emb, &observations(f), cfg).unwrap()
}

#[test]
fn noiseless_poses_are_exact() {
    let f = fixture(0.0, &[]);
    let r = run(&f, &PoseConfig::default());
    let (rot, cen, _) = errors(&f, &r);
    let (mr, mc) = (
        rot.iter().cloned().fold(0.0, f64::max),
        cen.iter().cloned().fold(0.0, f64::max),
    );
    println!(
        "gürültüsüz: maks rot {mr:.5} deg, maks merkez {:.4} mm",
        mc * 1e3
    );
    assert!(mr < 0.05 && mc < 5e-4, "rot {mr} merkez {mc}");
    assert!(r.frames.iter().all(|p| p.flag == FrameFlag::Ok));
    assert_eq!(r.shape.len(), f.truth_shape.len().min(50));
}

#[test]
fn noisy_poses_report_and_bound() {
    let f = fixture(0.5, &[]);
    let r = run(&f, &PoseConfig::default());
    let (rot, cen, rep) = errors(&f, &r);
    let (mr, mc, mp) = (median(&rot), median(&cen), median(&rep));
    println!(
        "0.5 px gürültü: medyan rot {mr:.4} deg, medyan merkez {:.3} mm, medyan yeniden izdüşüm RMS {mp:.3} px, maks rot {:.4}",
        mc * 1e3,
        rot.iter().cloned().fold(0.0, f64::max)
    );
    assert!(mp < 1.0, "yeniden izdüşüm {mp}");
    assert!(mr < 0.5, "rotasyon {mr}");
    let ok = r.frames.iter().filter(|p| p.flag == FrameFlag::Ok).count();
    assert!(ok >= N_FRAMES - 2, "çok kare bayraklandı: {ok}");
}

#[test]
fn expression_change_is_flagged() {
    let boosted = [7, 8, 20];
    let f = fixture(0.5, &boosted);
    let r = run(&f, &PoseConfig::default());
    for &k in &boosted {
        assert_eq!(r.frames[k].flag, FrameFlag::ExpressionChange, "kare {k}");
    }
    let ok = r.frames.iter().filter(|p| p.flag == FrameFlag::Ok).count();
    assert!(ok >= N_FRAMES - 6, "ok {ok}");
}

#[test]
fn corrupted_landmarks_are_flagged_high_residual() {
    let mut f = fixture(0.5, &[]);
    let mut rng = Rng(99);
    let bad = [4usize, 13, 22];
    for &k in &bad {
        for p in &mut f.landmarks[k] {
            p[0] += 40.0 * (rng.uniform() - 0.5);
            p[1] += 40.0 * (rng.uniform() - 0.5);
        }
    }
    let r = run(&f, &PoseConfig::default());
    for &k in &bad {
        assert_eq!(r.frames[k].flag, FrameFlag::HighResidual, "kare {k}");
    }
    // Bozuk kareler diğerlerini bozmamalı.
    let (rot, _, rep) = errors(&f, &r);
    let good: Vec<usize> = (0..N_FRAMES).filter(|k| !bad.contains(k)).collect();
    let gr: Vec<f64> = good.iter().map(|&k| rot[k]).collect();
    let gp: Vec<f64> = good.iter().map(|&k| rep[k]).collect();
    assert!(median(&gr) < 0.5 && median(&gp) < 1.0);
}

/// Kareye özgü gürültü (3 px) altında yumuşatma pürüzü ve hatayı azaltmalı.
#[test]
fn smoothing_reduces_jitter_and_error() {
    let f = fixture(3.0, &[]);
    // Eşik gevşek: tüm kareler Ok kalsın ki yumuşatma boşluksuz dizide sınansın.
    let base = PoseConfig {
        max_landmark_rms_px: 50.0,
        expr_outlier_sigma: 1e6,
        ..PoseConfig::default()
    };
    let raw = run(&f, &base);
    let smooth = run(
        &f,
        &PoseConfig {
            smooth_window: 1,
            ..base.clone()
        },
    );
    let rough = |r: &PoseResult| {
        let c: Vec<[f64; 3]> = r.frames.iter().map(|p| p.camera.camera_center()).collect();
        let n = c.len() - 2;
        (0..n)
            .map(|i| {
                (0..3)
                    .map(|a| (c[i][a] - 2.0 * c[i + 1][a] + c[i + 2][a]).powi(2))
                    .sum::<f64>()
                    .sqrt()
            })
            .sum::<f64>()
            / n as f64
    };
    let (r0, c0, p0) = errors(&f, &raw);
    let (r1, c1, p1) = errors(&f, &smooth);
    let mean = |v: &[f64]| v.iter().sum::<f64>() / v.len() as f64;
    let (j0, j1) = (rough(&raw), rough(&smooth));
    println!(
        "yumuşatma: pürüz {:.3}->{:.3} mm, rot {:.3}->{:.3} deg, merkez {:.2}->{:.2} mm, yeniden izdüşüm {:.2}->{:.2} px",
        j0 * 1e3,
        j1 * 1e3,
        mean(&r0),
        mean(&r1),
        mean(&c0) * 1e3,
        mean(&c1) * 1e3,
        mean(&p0),
        mean(&p1)
    );
    assert!(j1 < 0.8 * j0, "pürüz azalmadı");
    assert!(mean(&r1) <= mean(&r0), "rotasyon hatası arttı");
    assert!(mean(&c1) <= mean(&c0), "merkez hatası arttı");
    assert!(mean(&p1) <= mean(&p0), "yeniden izdüşüm hatası arttı");
}

#[test]
fn empty_and_invalid_config_error() {
    let f = fixture(0.0, &[]);
    assert!(estimate_frame_poses(&f.model, &f.emb, &[], &PoseConfig::default()).is_err());
    let cfg = PoseConfig {
        batch_size: 0,
        ..PoseConfig::default()
    };
    assert!(estimate_frame_poses(&f.model, &f.emb, &observations(&f), &cfg).is_err());
}

#[test]
fn pose_error_and_reprojection_units() {
    let a = Camera::look_at([0.0, 0.0, 0.5], [0.0, 0.0, 0.0], [0.0, 1.0, 0.0], 0.8, W, H);
    let (r, c) = pose_error(&a, &a);
    assert!(r.abs() < 1e-9 && c.abs() < 1e-12);

    // Aynı merkezde, kendi y ekseni etrafında 1 derece döndürülmüş kamera: merkez farkı 0, açı 1°.
    let th = 1.0_f64.to_radians();
    let (s, co) = th.sin_cos();
    let mut b = a.clone();
    let rz = [[co, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, co]];
    let mut rot = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            rot[i][j] = (0..3).map(|k| rz[i][k] * a.rotation[k][j]).sum();
        }
    }
    let center = a.camera_center();
    b.rotation = rot;
    b.translation = std::array::from_fn(|i| -(0..3).map(|j| rot[i][j] * center[j]).sum::<f64>());
    let (r, c) = pose_error(&a, &b);
    assert!((r - 1.0).abs() < 1e-9 && c < 1e-12, "r {r} c {c}");

    // Kamera 1 cm yana kayarsa merkez farkı 1 cm.
    let mut d = a.clone();
    d.translation[0] += 0.01;
    let (r, c) = pose_error(&a, &d);
    assert!(r < 1e-9 && (c - 0.01).abs() < 1e-12);

    // Optik eksen üzerindeki nokta: yalnız dönme altında piksel farkı ~ f·tan(1°).
    let pts = [[0.0, 0.0, 0.0]];
    let rms = reprojection_rms_px(&a, &b, &pts);
    assert!(rms > 1.0 && rms < 20.0, "rms {rms}");
    assert!(reprojection_rms_px(&a, &a, &pts) < 1e-12);
    // Kameranın arkasındaki nokta atlanır.
    assert!(reprojection_rms_px(&a, &a, &[[0.0, 0.0, 5.0]]).is_nan());
}
