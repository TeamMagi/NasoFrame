//! Gerçek bir `.nfm` modeliyle (ör. FLAME 2023 Open) geometri hattını
//! tohumlar üzerinden ölçen değerlendirme örneği.
//!
//! ```text
//! cargo run --release -p naso-refine --example real_eval -- \
//!     --model models/flame/flame2023_open.nfm --seeds 3 --out rapor.md
//! ```
//!
//! `--seeds` varsayılanı 3'tür (1 tohum iki koşuda ~45–55 s sürer; 5 tohum
//! birkaç dakika sınırını aşıyordu).
//!
//! Her tohum için gerçek modelle rastgele bir kimlik (şekil) ve hafif ifade
//! üretilir; üç görüntüde (yaw 0/±40°) 1 px landmark gürültüsü ve CPU render
//! silüeti kullanılır. Aynı vaka iki kez çalıştırılır: mükemmel yoğun UV/normal
//! öncülü ve `perturb_dense_prior` ile bozulmuş öncül.
//!
//! Ölçülenler (aşama başına): tüm köşelerde mm cinsinden ortalama/medyan/p95
//! hata, burun bölgesi ortalama hatası ve süre; ölçek tahmininin gerçek 1,0
//! değerine göre yüzde hatası ve `estimated` bayrağı; rig klinik ölçümlerinin
//! (burun uzunluğu, uç projeksiyonu, alar genişlik, nazofrontal/nazolabial açı)
//! mutlak hatasının tohum ortalaması ve en büyüğü.
//!
//! Rapor yalnız sayılar içerir; köşe koordinatı veya indeksi yazmaz. Model
//! dosyası Git dışıdır ve repoya kopyalanmaz.

use std::error::Error;
use std::path::PathBuf;
use std::time::Instant;

use naso_facemodel::densify::{DensifiedModel, densify_nose};
use naso_facemodel::rig::Rig;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, cylindrical_uv_split, detect_anatomy,
    regions_from_geometry,
};
use naso_facemodel::{FaceModel, FaceParams};
use naso_fit::{
    DensePrior, Eye, IrisObservation, MultiViewCase, MultiViewConfig, QualityPreset, ScaleInput,
    ScalePriors, SyntheticConfig, ViewInput, apply_scale, estimate_scale, fit_multiview,
    make_dense_prior, make_multiview_case, perturb_dense_prior,
};
use naso_refine::{HairConfig, HairView, NoseRefineConfig, NoseView, fit_hair_volume, refine_nose};
use naso_render::Camera;

type Res<T> = Result<T, Box<dyn Error>>;

/// Görünür iris çapı önseli (mm); `ScalePriors::default()` ile aynı.
const IRIS_MM: f64 = 11.7;

/// Fit'te kullanılan şekil bileşeni üst sınırı (model 300 taşır).
const FIT_SHAPES: usize = 100;
/// Fit'te kullanılan ifade bileşeni üst sınırı (model 100 taşır).
const FIT_EXPRS: usize = 50;
/// Yoğun öncül ızgara adımı, piksel.
const DENSE_STRIDE: u32 = 8;
/// Dış yineleme (kontur yeniden seçimi) sayısı.
const OUTER_ITERS: usize = 3;
/// Dış yineleme başına en fazla LM adımı.
const MAX_ITERS: usize = 60;
/// Burun ince ayarında dış yineleme sayısı.
const NOSE_OUTER_ITERS: usize = 1;
/// Burun ince ayarında dış tur başına en fazla LM adımı.
const NOSE_MAX_ITERS: usize = 12;
/// Burun ince ayarında normal örnekleme adımı, piksel.
const NOSE_NORMAL_STRIDE: u32 = 2;
/// Saç hacminde dış yineleme sayısı.
const HAIR_OUTER_ITERS: usize = 1;
/// Saç hacminde dış tur başına en fazla LM adımı.
const HAIR_MAX_ITERS: usize = 12;
/// Burun yoğunlaştırma seviyesi (gerçek modelde 1).
const DENSE_LEVELS: u32 = 1;
/// Sentetik kimlikte şekil katsayısı standart sapması (FLAME birim varyanslı).
const SHAPE_SIGMA: f64 = 1.0;
/// Sentetik kimlikte ifade katsayısı standart sapması; görüntü başına 0,5×.
const EXPR_SIGMA: f64 = 0.5;
/// Landmark piksel gürültüsü, piksel.
const PIXEL_NOISE: f64 = 1.0;
/// Bozulmuş yoğun öncülde UV gürültüsü.
const PERTURB_UV: f64 = 0.004;
/// Bozulmuş yoğun öncülde normal gürültüsü, derece.
const PERTURB_NORMAL_DEG: f64 = 5.0;
/// Bozulmuş yoğun öncülde aykırı piksel oranı.
const PERTURB_OUTLIER: f64 = 0.05;
/// Görüntülerin yaw açıları, derece.
const YAWS: [f64; 3] = [0.0, 40.0, -40.0];

/// Bir aşamanın tohum içi istatistikleri.
#[derive(Debug, Clone, Copy)]
struct StageStats {
    /// Süre, ms.
    ms: f64,
    /// Tüm köşelerde ortalama hata, mm.
    all_mean: f64,
    /// Tüm köşelerde medyan hata, mm.
    all_median: f64,
    /// Tüm köşelerde p95 hata, mm.
    all_p95: f64,
    /// Burun bölgesi ortalama hatası, mm.
    nose_mean: f64,
    /// Ölçekli benzerlik (Umeyama) hizasından sonra ortalama hata, mm: yalnız
    /// şekil hatası (poz/derinlik ve ölçek belirsizliği çıkarılmış).
    sim_mean: f64,
    /// Benzerlik hizasındaki ölçek oranı (1,0 = ölçek doğru).
    scale_ratio: f64,
}

/// Bir tohumun tek koşudaki sonucu.
#[derive(Debug, Clone)]
struct CaseOutcome {
    /// Aşama istatistikleri: fit_multiview, estimate_scale, refine_nose, fit_hair_volume.
    stages: [StageStats; 4],
    /// Ölçek tahmininin gerçek 1,0'a göre yüzde hatası.
    scale_pct_err: f64,
    /// Ölçek nüfus önseline mi dayanıyor?
    scale_estimated: bool,
    /// Klinik ölçümlerin mutlak hataları (mm/mm/mm/derece/derece).
    measurement_err: [f64; 5],
    /// Koşunun toplam süresi, ms.
    total_ms: f64,
}

/// Bir koşulun (mükemmel/bozulmuş) tohumlar üzerinden özeti.
#[derive(Debug, Clone)]
struct ConditionSummary {
    /// Aşama başına ortalama istatistikler.
    stages: [StageStats; 4],
    /// Ölçek yüzde hatası ortalaması.
    scale_pct_mean: f64,
    /// Ölçek yüzde hatası en büyüğü.
    scale_pct_max: f64,
    /// Tüm tohumlarda `estimated` bayrağı açık mı.
    scale_estimated_all: bool,
    /// Klinik ölçüm mutlak hatası ortalaması.
    measure_mean: [f64; 5],
    /// Klinik ölçüm mutlak hatası en büyüğü.
    measure_max: [f64; 5],
    /// Koşu başına ortalama toplam süre, ms.
    total_ms_mean: f64,
}

fn centroid(vertices: &[[f64; 3]], set: &[u32]) -> [f64; 3] {
    let mut c = [0.0; 3];
    for &i in set {
        for (a, v) in c.iter_mut().zip(vertices[i as usize]) {
            *a += v / set.len() as f64;
        }
    }
    c
}

/// Köşe başına mm cinsinden hata.
fn vertex_errors_mm(a: &[[f64; 3]], b: &[[f64; 3]]) -> Vec<f64> {
    a.iter()
        .zip(b)
        .map(|(p, q)| 1000.0 * (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f64>().sqrt())
        .collect()
}

/// Ortalama, medyan ve p95 (değerler boş değil).
fn summarize(values: &mut [f64]) -> (f64, f64, f64) {
    values.sort_by(f64::total_cmp);
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let median = values[values.len() / 2];
    let index = ((values.len() - 1) as f64 * 0.95).round() as usize;
    (mean, median, values[index])
}

/// Aşama istatistiklerini mevcut köşelerden üretir.
fn stage_stats(
    dense: &DensifiedModel,
    truth_dense: &[[f64; 3]],
    vertices: &[[f64; 3]],
    ms: f64,
) -> Res<StageStats> {
    let mut errors = vertex_errors_mm(vertices, truth_dense);
    let (all_mean, all_median, all_p95) = summarize(&mut errors);
    let nose = dense
        .regions
        .sets
        .get("nose")
        .ok_or("yoğun bölgelerde 'nose' yok")?;
    let nose_mean = nose.iter().map(|&i| errors[i as usize]).sum::<f64>() / nose.len() as f64;
    let (rotation, translation, scale_ratio) = naso_mesh::rigid_align(vertices, truth_dense, true);
    let aligned: Vec<[f64; 3]> = vertices
        .iter()
        .map(|p| {
            let mut out = translation;
            for (i, slot) in out.iter_mut().enumerate() {
                for (j, &value) in p.iter().enumerate() {
                    *slot += scale_ratio * rotation[i][j] * value;
                }
            }
            out
        })
        .collect();
    let (sim_mean, _, _) = summarize(&mut vertex_errors_mm(&aligned, truth_dense));
    Ok(StageStats {
        ms,
        all_mean,
        all_median,
        all_p95,
        nose_mean,
        sim_mean,
        scale_ratio,
    })
}

/// Tek bir tohumu verilen yoğun öncüllerle uçtan uca çalıştırır.
#[allow(clippy::too_many_arguments)]
fn run_case(
    model: &FaceModel,
    dense: &DensifiedModel,
    topo: &TopologyFile,
    case: &MultiViewCase,
    cfg: &SyntheticConfig,
    truth_dense: &[[f64; 3]],
    mv_cfg: &MultiViewConfig,
    uv: &[Vec<[f32; 2]>],
    normal: &[Vec<[f32; 3]>],
) -> Res<CaseOutcome> {
    let clock = Instant::now();
    let lap = |t: Instant| t.elapsed().as_secs_f64() * 1e3;

    let weights: Vec<Vec<f64>> = case
        .views
        .iter()
        .map(|v| v.visible.iter().map(|&b| f64::from(u8::from(b))).collect())
        .collect();
    let inputs: Vec<ViewInput> = case
        .views
        .iter()
        .enumerate()
        .map(|(k, v)| ViewInput {
            intrinsics: (v.camera.fx, v.camera.fy, v.camera.cx, v.camera.cy),
            width: cfg.width,
            height: cfg.height,
            landmarks_2d: &v.landmarks_2d,
            landmark_weights: Some(&weights[k]),
            silhouette: Some(&v.silhouette),
            dense: Some(DensePrior {
                width: cfg.width,
                height: cfg.height,
                uv: &uv[k],
                normal: Some(&normal[k]),
                confidence: None,
            }),
        })
        .collect();

    // 1. Çok görüntülü fit.
    let t = Instant::now();
    let fit = fit_multiview(model, &case.embedding, &inputs, mv_cfg)?;
    let mut params = FaceParams::zeros(model);
    params.shape[..fit.shape.len()].copy_from_slice(&fit.shape);
    params.expression[..fit.views[0].expression.len()].copy_from_slice(&fit.views[0].expression);
    let mut fitted = model.evaluate(&params)?.vertices;
    let fit_ms = lap(t);
    eprintln!("  fit_multiview: {fit_ms:.0} ms");
    let fit_stats = stage_stats(dense, truth_dense, &dense.dense_vertices(&fitted), fit_ms)?;

    // 2. Ölçek: iris gözlemleri gerçek geometriden; gerçek modelde iris + IPD önseli.
    let t = Instant::now();
    let left_set = topo
        .regions
        .get("left_eye")
        .ok_or("topolojide 'left_eye' bölgesi yok")?;
    let right_set = topo
        .regions
        .get("right_eye")
        .ok_or("topolojide 'right_eye' bölgesi yok")?;
    let truth_base = &case.views[0].true_vertices;
    let view0 = &fit.views[0];
    let true_cam = &case.views[0].camera;
    let iris = [(Eye::Left, left_set), (Eye::Right, right_set)].map(|(eye, set)| {
        let z = true_cam.world_to_camera(centroid(truth_base, set))[2];
        IrisObservation {
            eye,
            radius_px: true_cam.fx * (IRIS_MM * 0.5e-3) / z,
        }
    });
    let scale_in = ScaleInput {
        intrinsics: (true_cam.fx, true_cam.fy, true_cam.cx, true_cam.cy),
        rotation: view0.rotation,
        translation: view0.translation,
        left_eye_model: centroid(&fitted, left_set),
        right_eye_model: centroid(&fitted, right_set),
        iris: &iris,
        known_ipd_mm: None,
    };
    let est = estimate_scale(&scale_in, &ScalePriors::default())?;
    let mut translations: Vec<[f64; 3]> = fit.views.iter().map(|v| v.translation).collect();
    let mut t0 = translations[0];
    apply_scale(&mut fitted, &mut t0, est.scale);
    translations[0] = t0;
    for tr in translations.iter_mut().skip(1) {
        for v in tr.iter_mut() {
            *v *= est.scale;
        }
    }
    let scale_ms = lap(t);
    eprintln!("  estimate_scale: {scale_ms:.0} ms");
    let scale_stats = stage_stats(dense, truth_dense, &dense.dense_vertices(&fitted), scale_ms)?;
    let scale_pct_err = 100.0 * (est.scale - 1.0).abs();

    // Fit edilmiş (ölçeklenmiş) kameralar.
    let cams: Vec<Camera> = case
        .views
        .iter()
        .zip(fit.views.iter().zip(&translations))
        .map(|(v, (r, &translation))| Camera {
            rotation: r.rotation,
            translation,
            ..v.camera.clone()
        })
        .collect();

    // 3. Burun ince ayarı (yoğun mesh).
    let t = Instant::now();
    let mut dense_mesh = dense.subdivision.mesh.clone();
    dense_mesh
        .positions
        .clone_from(&dense.dense_vertices(&fitted));
    let nose_views: Vec<NoseView> = cams
        .iter()
        .zip(&case.views)
        .zip(normal)
        .map(|((camera, v), normal)| NoseView {
            camera,
            silhouette: &v.silhouette,
            normal: Some(normal),
        })
        .collect();
    let nose_cfg = NoseRefineConfig {
        outer_iters: NOSE_OUTER_ITERS,
        max_iters: NOSE_MAX_ITERS,
        normal_stride: NOSE_NORMAL_STRIDE,
        ..NoseRefineConfig::default()
    };
    let nose = refine_nose(&dense_mesh, &dense.regions, &nose_views, &nose_cfg)?;
    let nose_ms = lap(t);
    eprintln!("  refine_nose: {nose_ms:.0} ms");
    let nose_stats = stage_stats(dense, truth_dense, &nose.vertices, nose_ms)?;

    // 4. Saç hacmi (silüetlerle).
    let t = Instant::now();
    dense_mesh.positions.clone_from(&nose.vertices);
    let hair_views: Vec<HairView> = cams
        .iter()
        .zip(&case.views)
        .map(|(camera, v)| HairView {
            camera,
            silhouette: &v.silhouette,
        })
        .collect();
    let hair_cfg = HairConfig {
        outer_iters: HAIR_OUTER_ITERS,
        max_iters: HAIR_MAX_ITERS,
        ..HairConfig::default()
    };
    let hair = fit_hair_volume(&dense_mesh, &dense.regions, &hair_views, &hair_cfg)?;
    let hair_ms = lap(t);
    eprintln!("  fit_hair_volume: {hair_ms:.0} ms");
    let hair_stats = stage_stats(dense, truth_dense, &hair.vertices, hair_ms)?;

    let m_truth = dense.rig.measurements(truth_dense);
    let m_fit = dense.rig.measurements(&hair.vertices);
    let measurement_err = [
        (m_fit.nose_length_mm - m_truth.nose_length_mm).abs(),
        (m_fit.tip_projection_mm - m_truth.tip_projection_mm).abs(),
        (m_fit.alar_width_mm - m_truth.alar_width_mm).abs(),
        (m_fit.nasofrontal_angle_deg - m_truth.nasofrontal_angle_deg).abs(),
        (m_fit.nasolabial_angle_deg - m_truth.nasolabial_angle_deg).abs(),
    ];

    Ok(CaseOutcome {
        stages: [fit_stats, scale_stats, nose_stats, hair_stats],
        scale_pct_err,
        scale_estimated: est.estimated,
        measurement_err,
        total_ms: lap(clock),
    })
}

/// Tohum sonuçlarını koşul özetine indirger.
fn summarize_condition(runs: &[CaseOutcome]) -> ConditionSummary {
    let count = runs.len() as f64;
    let stages = std::array::from_fn(|stage| StageStats {
        ms: runs.iter().map(|r| r.stages[stage].ms).sum::<f64>() / count,
        all_mean: runs.iter().map(|r| r.stages[stage].all_mean).sum::<f64>() / count,
        all_median: runs.iter().map(|r| r.stages[stage].all_median).sum::<f64>() / count,
        all_p95: runs.iter().map(|r| r.stages[stage].all_p95).sum::<f64>() / count,
        nose_mean: runs.iter().map(|r| r.stages[stage].nose_mean).sum::<f64>() / count,
        sim_mean: runs.iter().map(|r| r.stages[stage].sim_mean).sum::<f64>() / count,
        scale_ratio: runs
            .iter()
            .map(|r| r.stages[stage].scale_ratio)
            .sum::<f64>()
            / count,
    });
    let scale_pct_max = runs
        .iter()
        .map(|r| r.scale_pct_err)
        .fold(f64::NEG_INFINITY, f64::max);
    let measure_mean =
        std::array::from_fn(|i| runs.iter().map(|r| r.measurement_err[i]).sum::<f64>() / count);
    let measure_max = std::array::from_fn(|i| {
        runs.iter()
            .map(|r| r.measurement_err[i])
            .fold(f64::NEG_INFINITY, f64::max)
    });
    ConditionSummary {
        stages,
        scale_pct_mean: runs.iter().map(|r| r.scale_pct_err).sum::<f64>() / count,
        scale_pct_max,
        scale_estimated_all: runs.iter().all(|r| r.scale_estimated),
        measure_mean,
        measure_max,
        total_ms_mean: runs.iter().map(|r| r.total_ms).sum::<f64>() / count,
    }
}

fn condition_table(summary: &ConditionSummary) -> String {
    let names = [
        "fit_multiview",
        "estimate_scale",
        "refine_nose",
        "fit_hair_volume",
    ];
    let mut rows = vec![
        "| Aşama | Süre ort. (ms) | Ham ort. (mm) | Medyan (mm) | p95 (mm) | Burun ort. (mm) | Benzerlik hizalı ort. (mm) | Ölçek oranı |"
            .to_owned(),
        "|---|---:|---:|---:|---:|---:|---:|---:|".to_owned(),
    ];
    for (name, stats) in names.iter().zip(&summary.stages) {
        rows.push(format!(
            "| {name} | {:.1} | {:.3} | {:.3} | {:.3} | {:.3} | {:.3} | {:.4} |",
            stats.ms,
            stats.all_mean,
            stats.all_median,
            stats.all_p95,
            stats.nose_mean,
            stats.sim_mean,
            stats.scale_ratio
        ));
    }
    rows.join("\n")
}

fn measurement_table(perfect: &ConditionSummary, perturbed: &ConditionSummary) -> String {
    let names = [
        "Burun uzunluğu (mm)",
        "Uç projeksiyonu (mm)",
        "Alar genişlik (mm)",
        "Nazofrontal açı (derece)",
        "Nazolabial açı (derece)",
    ];
    let mut rows = vec![
        "| Klinik ölçüm | Mükemmel ort. | Mükemmel en büyük | Bozulmuş ort. | Bozulmuş en büyük |"
            .to_owned(),
        "|---|---:|---:|---:|---:|".to_owned(),
    ];
    for (i, name) in names.iter().enumerate() {
        rows.push(format!(
            "| {name} | {:.3} | {:.3} | {:.3} | {:.3} |",
            perfect.measure_mean[i],
            perfect.measure_max[i],
            perturbed.measure_mean[i],
            perturbed.measure_max[i]
        ));
    }
    rows.join("\n")
}

fn write_report(
    model_path: &std::path::Path,
    model: &FaceModel,
    seed_count: usize,
    dense_vertices: usize,
    timing: (f64, f64),
    perfect: &ConditionSummary,
    perturbed: &ConditionSummary,
) -> String {
    let (setup_ms, total_seconds) = timing;
    let model_name = model_path
        .file_name()
        .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
    let estimated = if perfect.scale_estimated_all && perturbed.scale_estimated_all {
        "true"
    } else {
        "false"
    };
    format!(
        "# Gerçek model geometri değerlendirmesi\n\n\
         - Model: {model_name} ({}, {} köşe, {} yüz)\n\
         - Tohum sayısı: {seed_count}\n\
         - Görüntü: 640×480; yaw 0/+40/−40°; landmark piksel gürültüsü {PIXEL_NOISE} px\n\
         - Sentetik kimlik: şekil sigma {SHAPE_SIGMA}, ifade sigma {EXPR_SIGMA} (görüntü başına 0,5×); \
         kimlik ve ifade fitin kullandığı bileşen alt uzayında üretildi\n\
         - Fit bileşenleri: {FIT_SHAPES}/{} şekil, {FIT_EXPRS}/{} ifade; yoğun öncül adımı {DENSE_STRIDE} px; \
         dış yineleme {OUTER_ITERS}; en fazla {MAX_ITERS} LM adımı\n\
         - İnce ayar: burun yoğunlaştırma {DENSE_LEVELS} seviye; burun dış yineleme {NOSE_OUTER_ITERS}, \
         en fazla {NOSE_MAX_ITERS} LM adımı, normal adımı {NOSE_NORMAL_STRIDE} px; saç dış yineleme \
         {HAIR_OUTER_ITERS}, en fazla {HAIR_MAX_ITERS} LM adımı\n\
         - Bozulmuş yoğun öncül: UV sigma {PERTURB_UV}, normal {PERTURB_NORMAL_DEG}°, \
         aykırı piksel oranı {PERTURB_OUTLIER}\n\
         - Yoğun mesh: {} köşe; kurulum (topoloji, rig, yoğunlaştırma) {setup_ms:.1} ms\n\
         - Toplam çalışma süresi: {total_seconds:.1} s\n\n\
         ## Mükemmel yoğun öncül\n\n{}\n\n\
         - Ölçek: ortalama %{:.3}, en büyük %{:.3} hata; estimated={estimated}\n\
         - Koşu başına ortalama toplam süre: {:.1} ms\n\n\
         ## Bozulmuş yoğun öncül\n\n{}\n\n\
         - Ölçek: ortalama %{:.3}, en büyük %{:.3} hata; estimated={estimated}\n\
         - Koşu başına ortalama toplam süre: {:.1} ms\n\n\
         ## Klinik ölçüm hatası\n\n{}\n",
        model.source(),
        model.vertex_count(),
        model.face_count(),
        model.shape_count(),
        model.expr_count(),
        dense_vertices,
        condition_table(perfect),
        perfect.scale_pct_mean,
        perfect.scale_pct_max,
        perfect.total_ms_mean,
        condition_table(perturbed),
        perturbed.scale_pct_mean,
        perturbed.scale_pct_max,
        perturbed.total_ms_mean,
        measurement_table(perfect, perturbed)
    )
}

fn main() -> Res<()> {
    let mut model_path: Option<PathBuf> = None;
    // Varsayılan 3: 5 tohumda toplam süre birkaç dakikayı aşıyordu (raporda yazılır).
    let mut seeds = 3_usize;
    let mut out: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str().unwrap_or("") {
            "--model" => {
                model_path = Some(PathBuf::from(
                    args.next().ok_or("--model için dosya verilmedi")?,
                ));
            }
            "--seeds" => {
                let value = args.next().ok_or("--seeds için sayı verilmedi")?;
                seeds = value
                    .to_str()
                    .and_then(|text| text.parse().ok())
                    .ok_or("--seeds sayı olmalı")?;
            }
            "--out" => {
                out = Some(PathBuf::from(
                    args.next().ok_or("--out için dosya verilmedi")?,
                ));
            }
            other => return Err(format!("bilinmeyen argüman: {other}").into()),
        }
    }
    let model_path = model_path.ok_or("--model zorunlu")?;
    if seeds == 0 {
        return Err("--seeds en az 1 olmalı".into());
    }

    let clock = Instant::now();

    // Kurulum: model, anatomik topoloji/rig ve yoğunlaştırma (tohumdan bağımsız).
    let t = Instant::now();
    let model = FaceModel::load(&model_path)?;
    let base = model.template_mesh();
    let anatomy = detect_anatomy(&base)?;
    let spec = RegionSpec::from_anatomy(&base, &anatomy);
    let regions = regions_from_geometry(&base, &spec);
    let refs = ReferenceVertices::from_anatomy(&anatomy);
    let topo = TopologyFile::build(&model, regions, refs)?;
    let rig = Rig::build_from_anatomy(&model, &topo, &anatomy)?;
    let split = cylindrical_uv_split(&base);
    if split.mesh.faces != topo.uv.faces || split.source_vertex != topo.uv.source_vertex {
        return Err("topoloji UV bölmesi cylindrical_uv_split ile tutarsız".into());
    }
    // Gerçek modelde burun bölgesi büyük; 2 seviye yoğunlaştırma refine_nose
    // çözücüsünü (yoğun m×m) dakikalara çıkarır. 1 seviye yeterli ayrıntı verir.
    let dense = densify_nose(&model, &topo, &rig, DENSE_LEVELS)?;
    let setup_ms = t.elapsed().as_secs_f64() * 1e3;
    eprintln!(
        "kurulum: {setup_ms:.0} ms; yoğun {} köşe, nose {} köşe",
        dense.subdivision.mesh.vertex_count(),
        dense.regions.sets.get("nose").map_or(0, Vec::len)
    );

    let mut mv_cfg = MultiViewConfig::preset(QualityPreset::High, &model);
    mv_cfg.n_shape = FIT_SHAPES.min(model.shape_count());
    mv_cfg.n_expr = FIT_EXPRS.min(model.expr_count());
    mv_cfg.outer_iters = OUTER_ITERS;
    mv_cfg.max_iters = MAX_ITERS;
    if let Some(dense_cfg) = &mut mv_cfg.dense {
        dense_cfg.stride = DENSE_STRIDE;
    }

    let mut perfect_runs = Vec::with_capacity(seeds);
    let mut perturbed_runs = Vec::with_capacity(seeds);
    for seed in 0..seeds as u64 {
        let cfg = SyntheticConfig {
            seed,
            shape_sigma: SHAPE_SIGMA,
            expr_sigma: EXPR_SIGMA,
            // Gerçek kimlik, fitin kullandığı alt uzayda üretilir; aksi hâlde
            // ölçülen hata modelin kesme hatasını da içerir.
            shape_components: Some(FIT_SHAPES),
            expr_components: Some(FIT_EXPRS),
            pixel_noise: PIXEL_NOISE,
            ..SyntheticConfig::default()
        };
        let case = make_multiview_case(&model, &cfg, &YAWS);
        let truth_dense = dense.dense_vertices(&case.views[0].true_vertices);
        let (uvs, normals): (Vec<_>, Vec<_>) = case
            .views
            .iter()
            .map(|v| make_dense_prior(&model, v, &split))
            .unzip();

        perfect_runs.push(run_case(
            &model,
            &dense,
            &topo,
            &case,
            &cfg,
            &truth_dense,
            &mv_cfg,
            &uvs,
            &normals,
        )?);

        let mut bad_uv = uvs.clone();
        let mut bad_normal = normals.clone();
        for (k, (uv, normal)) in bad_uv.iter_mut().zip(bad_normal.iter_mut()).enumerate() {
            perturb_dense_prior(
                uv,
                normal,
                PERTURB_UV,
                PERTURB_NORMAL_DEG,
                PERTURB_OUTLIER,
                seed.wrapping_mul(0x9E37_79B9).wrapping_add(k as u64 + 1),
            );
        }
        perturbed_runs.push(run_case(
            &model,
            &dense,
            &topo,
            &case,
            &cfg,
            &truth_dense,
            &mv_cfg,
            &bad_uv,
            &bad_normal,
        )?);
    }

    let perfect = summarize_condition(&perfect_runs);
    let perturbed = summarize_condition(&perturbed_runs);
    let total_seconds = clock.elapsed().as_secs_f64();
    let report = write_report(
        &model_path,
        &model,
        seeds,
        dense.subdivision.mesh.vertex_count(),
        (setup_ms, total_seconds),
        &perfect,
        &perturbed,
    );

    match out {
        Some(path) => {
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, report)?;
            println!("rapor yazıldı: {}", path.display());
        }
        None => print!("{report}"),
    }
    Ok(())
}
