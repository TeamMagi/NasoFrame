//! Uçtan uca geometri hattı: `worker` entegrasyonu için başvuru.
//!
//! ```text
//! cargo run --release -p naso-refine --example geometry_pipeline -- [--model <nfm>] [--out <dizin>]
//! ```
//!
//! `--model` verilmezse sentetik `tiny_model(42)` ve bugünkü sentetik yol
//! (iris ölçeği, `build_synthetic` rig, 2 seviye yoğunlaştırma) aynen kullanılır.
//! `--model` verilirse gerçek model yüklenir; anatomik topoloji/rig
//! (`detect_anatomy`, `RegionSpec::from_anatomy`, `Rig::build_from_anatomy`) ve
//! iris + IPD önseli kullanılır; fit bileşenleri ve yoğunlaştırma gerçek modelin
//! boyutuna göre sınırlanır.
//!
//! Aşamalar: model + topoloji + rig → çok görüntülü sentetik vaka (3 görüntü,
//! yaw 0/±40°, 1 px landmark gürültüsü, silüet, mükemmel yoğun UV/normal öncülü)
//! → `fit_multiview(High)` → ölçek (iris, gerçek geometriden) → `densify_nose`
//! → `refine_nose` → `fit_hair_volume` → dışa aktarma.
//!
//! # Köşe uzayları (bölünmüş köşelerin eşlenmesi)
//!
//! * Taban uzayı: `N` model köşesi. Fit, ölçek ve rig orijinal uzayda kalır.
//! * Yoğun uzay: `densify_nose` sonrası `Nd >= N` köşe; ilk `N` köşe tabanla aynı
//!   sırada, yeni köşeler sonda. `yoğun = U · taban` (`Upsample`, doğrusal).
//!   `refine_nose` / `fit_hair_volume` bu uzayda çalışır, köşe sırasını korur.
//! * Bölünmüş (UV dikişli) uzay: `TopologyFile::uv.source_vertex[i]` (`i < M`)
//!   bölünmüş köşenin TABAN kaynağıdır; ilk `N` köşe kimlik, `M - N` dikiş kopyası
//!   sonda. GLB'de dikiş kopyaları aynı konumda, farklı UV'dedir.
//!
//! Yoğun mesh'in bölünmüş hâli (`split_dense`): bölünmüş mesh'in ilk `M` köşesi
//! AYNEN korunur (`i < M` için konum = `yoğun[source_vertex[i]]`). Yoğun yüzün
//! `face_parent` ebeveyni `p` ise, taban köşe köşeleri `p` yüzünün bölünmüş
//! karşılığındaki (dikişe göre doğru kopya) köşeye bağlanır. Yeni köşenin UV'si,
//! `Upsample` satırındaki kaynak köşelerin (hepsi `p` yüzünün köşesi) bölünmüş
//! UV'lerinin aynı ağırlıklarla birleşimidir. Aynı yeni köşe iki farklı UV
//! alırsa (dikiş yoğun bölgeden geçerse) ayrı köşe olarak çoğaltılır. Çıktı
//! `source_dense[j]` = bölünmüş-yoğun köşe `j`'nin YOĞUN kaynak köşesidir; yani
//! konum = `yoğun[source_dense[j]]` ve taban uzayına `Upsample` ile inilir.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::PathBuf;
use std::time::Instant;

use naso_facemodel::densify::{DensifiedModel, densify_nose};
use naso_facemodel::rig::{Measurements, Rig};
use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, cylindrical_uv_split, detect_anatomy,
    regions_from_geometry,
};
use naso_facemodel::{FaceModel, FaceParams};
use naso_fit::{
    DensePrior, Eye, IrisObservation, MultiViewConfig, QualityPreset, ScaleEstimate, ScaleInput,
    ScalePriors, ScaleSource, SyntheticConfig, ViewInput, apply_scale, estimate_scale,
    fit_multiview, make_dense_prior, make_multiview_case,
};
use naso_glb::{GlbScene, write_glb_file};
use naso_mesh::TriMesh;
use naso_refine::{HairConfig, HairView, NoseRefineConfig, NoseView, fit_hair_volume, refine_nose};
use naso_render::Camera;

type Res<T> = Result<T, Box<dyn Error>>;

/// Görünür iris çapı önseli (mm); `ScalePriors::default()` ile aynı.
const IRIS_MM: f64 = 11.7;

/// Gerçek modelde fit edilen şekil bileşeni sayısı (model 300 taşır).
const REAL_SHAPES: usize = 100;
/// Gerçek modelde fit edilen ifade bileşeni sayısı (model 100 taşır).
const REAL_EXPRS: usize = 50;
/// Gerçek modelde yoğun öncül ızgara adımı, piksel.
const REAL_DENSE_STRIDE: u32 = 8;
/// Gerçek modelde burun yoğunlaştırma seviyesi; 2 seviye çözücüyü dakikalara çıkarır.
const REAL_DENSE_LEVELS: u32 = 1;

fn centroid(vertices: &[[f64; 3]], set: &[u32]) -> [f64; 3] {
    let mut c = [0.0; 3];
    for &i in set {
        for (a, v) in c.iter_mut().zip(vertices[i as usize]) {
            *a += v / set.len() as f64;
        }
    }
    c
}

fn mean_error_mm(a: &[[f64; 3]], b: &[[f64; 3]]) -> f64 {
    let sum: f64 = a
        .iter()
        .zip(b)
        .map(|(p, q)| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f64>().sqrt())
        .sum();
    1000.0 * sum / a.len() as f64
}

/// JSON sayısı; sonlu olmayan değer `null` olur.
fn num(x: f64) -> String {
    if x.is_finite() {
        format!("{x}")
    } else {
        "null".to_owned()
    }
}

fn measurements_json(m: &Measurements) -> String {
    format!(
        "{{\"nose_length_mm\": {}, \"tip_projection_mm\": {}, \"alar_width_mm\": {}, \
         \"nasofrontal_angle_deg\": {}, \"nasolabial_angle_deg\": {}, \"dorsal_deviation_mm\": {}}}",
        num(m.nose_length_mm),
        num(m.tip_projection_mm),
        num(m.alar_width_mm),
        num(m.nasofrontal_angle_deg),
        num(m.nasolabial_angle_deg),
        num(m.dorsal_deviation_mm)
    )
}

/// Yoğun mesh'in dikiş bölünmüş hâli; ayrıntı için modül belgesine bakın.
///
/// Döner: `(bölünmüş-yoğun mesh (konumlar `dense_positions`'tan), source_dense)`.
fn split_dense(
    base_faces: &[[u32; 3]],
    split: &TriMesh,
    source_vertex: &[u32],
    dense: &DensifiedModel,
    dense_positions: &[[f64; 3]],
) -> Res<(TriMesh, Vec<u32>)> {
    let n = dense.subdivision.upsample.n_source;
    let uv_split = split.uvs.as_ref().ok_or("bölünmüş mesh'te uv yok")?;
    let m = split.positions.len();
    let dense_mesh = &dense.subdivision.mesh;
    let mut source_dense: Vec<u32> = source_vertex.to_vec();
    let mut uvs: Vec<[f64; 2]> = uv_split.clone();
    let mut extra: BTreeMap<(u32, [u64; 2]), u32> = BTreeMap::new();
    let mut faces = Vec::with_capacity(dense_mesh.faces.len());
    for (f, face) in dense_mesh.faces.iter().enumerate() {
        let p = dense.subdivision.face_parent[f] as usize;
        let (bf, sf) = (base_faces[p], split.faces[p]);
        // Taban köşe -> p yüzünün bölünmüş köşesi.
        let copy = |base: u32| -> Res<u32> {
            let k = bf
                .iter()
                .position(|&c| c == base)
                .ok_or("kaynak köşe ebeveyn yüzde değil")?;
            Ok(sf[k])
        };
        let mut out = [0u32; 3];
        for (slot, &d) in out.iter_mut().zip(face) {
            if (d as usize) < n {
                *slot = copy(d)?;
                continue;
            }
            let mut uv = [0.0; 2];
            for &(src, w) in &dense.subdivision.upsample.rows[d as usize] {
                let s = copy(src)? as usize;
                uv[0] += w * uv_split[s][0];
                uv[1] += w * uv_split[s][1];
            }
            let key = (d, [uv[0].to_bits(), uv[1].to_bits()]);
            *slot = *extra.entry(key).or_insert_with(|| {
                source_dense.push(d);
                uvs.push(uv);
                (source_dense.len() - 1) as u32
            });
        }
        faces.push(out);
    }
    debug_assert!(source_dense.len() >= m);
    let positions = source_dense
        .iter()
        .map(|&d| dense_positions[d as usize])
        .collect();
    let mut mesh = TriMesh::new(positions, faces)?;
    mesh.uvs = Some(uvs);
    Ok((mesh.with_vertex_normals(), source_dense))
}

fn main() -> Res<()> {
    // Argümanlar: isteğe bağlı `--model <nfm>` ve çıktı dizini (`--out <dizin>`
    // ya da konumsal). `--model` yoksa sentetik `tiny_model` kullanılır.
    let mut model_path: Option<PathBuf> = None;
    let mut out_dir: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str().unwrap_or("") {
            "--model" => {
                model_path = Some(PathBuf::from(
                    args.next().ok_or("--model için dosya verilmedi")?,
                ));
            }
            "--out" => {
                out_dir = Some(PathBuf::from(
                    args.next().ok_or("--out için dizin verilmedi")?,
                ));
            }
            other => out_dir = Some(PathBuf::from(other)),
        }
    }
    let out_dir = out_dir.unwrap_or_else(|| std::env::temp_dir().join("naso_geometry_pipeline"));
    std::fs::create_dir_all(&out_dir)?;

    let mut stages: Vec<(&str, f64, f64)> = Vec::new(); // (ad, ms, hata mm)
    let clock = Instant::now();
    let lap = |t: Instant| t.elapsed().as_secs_f64() * 1e3;

    // 1. Model + topoloji + rig. Gerçek modelde anatomik yol kullanılır.
    let t = Instant::now();
    let (model, topo, rig): (FaceModel, TopologyFile, Rig) = match &model_path {
        Some(path) => {
            let model = FaceModel::load(path)?;
            let base = model.template_mesh();
            let anatomy = detect_anatomy(&base)?;
            let regions = regions_from_geometry(&base, &RegionSpec::from_anatomy(&base, &anatomy));
            let refs = ReferenceVertices::from_anatomy(&anatomy);
            let topo = TopologyFile::build(&model, regions, refs)?;
            let rig = Rig::build_from_anatomy(&model, &topo, &anatomy)?;
            (model, topo, rig)
        }
        None => {
            let model: FaceModel = tiny_model(42);
            let base = model.template_mesh();
            let regions = regions_from_geometry(&base, &RegionSpec::synthetic_default(&base));
            let refs = ReferenceVertices::from_geometry(&base)?;
            let topo = TopologyFile::build(&model, regions, refs)?;
            let rig = Rig::build_synthetic(&model, &topo)?;
            (model, topo, rig)
        }
    };
    let base = model.template_mesh();
    let split = cylindrical_uv_split(&base);
    if split.mesh.faces != topo.uv.faces || split.source_vertex != topo.uv.source_vertex {
        return Err("topoloji UV bölmesi cylindrical_uv_split ile tutarsız".into());
    }
    let setup_ms = lap(t);

    // 2. Sentetik çok görüntülü vaka + mükemmel yoğun öncüller. Gerçek modelde
    // kimlik/ifade, fitin kullanacağı bileşen alt uzayında üretilir.
    let t = Instant::now();
    let cfg = SyntheticConfig {
        pixel_noise: 1.0,
        shape_components: model_path.is_some().then_some(REAL_SHAPES),
        expr_components: model_path.is_some().then_some(REAL_EXPRS),
        ..SyntheticConfig::default()
    };
    let yaws = [0.0, 40.0, -40.0];
    let case = make_multiview_case(&model, &cfg, &yaws);
    let (uvs, normals): (Vec<_>, Vec<_>) = case
        .views
        .iter()
        .map(|v| make_dense_prior(&model, v, &split))
        .unzip();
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
                uv: &uvs[k],
                normal: Some(&normals[k]),
                confidence: None,
            }),
        })
        .collect();
    let case_ms = lap(t);

    // Gerçek yüz: görüntü 0'ın ifadesi (rekonstrüksiyon hedefi). Yoğun uzay aşağıda.
    let truth_base = &case.views[0].true_vertices;

    // 3. Çok görüntülü fit (High).
    let t = Instant::now();
    let mut mv_cfg = MultiViewConfig::preset(QualityPreset::High, &model);
    if model_path.is_some() {
        // Gerçek modelde 300/100 bileşen ve 4 px yoğun öncül pratik değil;
        // fit hatası ölçümü için 100/50 ve 8 px yeterli ve hızlı.
        mv_cfg.n_shape = REAL_SHAPES.min(model.shape_count());
        mv_cfg.n_expr = REAL_EXPRS.min(model.expr_count());
        mv_cfg.outer_iters = 3;
        mv_cfg.max_iters = 60;
        if let Some(dense_cfg) = &mut mv_cfg.dense {
            dense_cfg.stride = REAL_DENSE_STRIDE;
        }
    }
    let fit = fit_multiview(&model, &case.embedding, &inputs, &mv_cfg)?;
    let mut params = FaceParams::zeros(&model);
    params.shape[..fit.shape.len()].copy_from_slice(&fit.shape);
    params.expression[..fit.views[0].expression.len()].copy_from_slice(&fit.views[0].expression);
    let mut fitted = model.evaluate(&params)?.vertices;
    let fit_ms = lap(t);

    // Yoğun uzay kurulumu (hata ölçümü için gerekli; süre 5. aşamaya yazılır).
    let t = Instant::now();
    let dense = densify_nose(
        &model,
        &topo,
        &rig,
        if model_path.is_some() {
            REAL_DENSE_LEVELS
        } else {
            2
        },
    )?;
    let densify_ms = lap(t);
    let truth_dense = dense.dense_vertices(truth_base);
    let mean_face = dense.dense_vertices(model.template());

    stages.push(("setup", setup_ms + case_ms, f64::NAN));
    stages.push((
        "mean_face(ref)",
        0.0,
        mean_error_mm(&mean_face, &truth_dense),
    ));
    stages.push((
        "fit_multiview",
        fit_ms,
        mean_error_mm(&dense.dense_vertices(&fitted), &truth_dense),
    ));

    // 4. Ölçek: iris yarıçapı gerçek geometriden; fit'in göz merkezleri.
    let t = Instant::now();
    let eye_sets = |name: &str| topo.regions.get(name).ok_or(format!("bölge yok: {name}"));
    let (left_set, right_set) = (eye_sets("left_eye")?, eye_sets("right_eye")?);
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
    // Sentetik tiny_model insan ölçeğinde DEĞİL (göz merkezleri arası ~117 mm);
    // 63 mm IPD nüfus önseli ölçeği yanlış yöne çeker. Bu yüzden sentetik hatta
    // ölçek yalnız iris ile uygulanır. Gerçek FLAME'de göz merkezleri arası
    // ~63 mm olduğundan varsayılan (iris + IPD) önseli kullanılır.
    // Karşılaştırma için varsayılan sonuç da raporlanır.
    let scale_priors = if model_path.is_some() {
        ScalePriors::default()
    } else {
        ScalePriors {
            combine_ipd_prior: false,
            ..ScalePriors::default()
        }
    };
    let est: ScaleEstimate = estimate_scale(&scale_in, &scale_priors)?;
    let with_ipd_prior = estimate_scale(&scale_in, &ScalePriors::default())?;
    let ipd_fit_mm = 1000.0
        * (0..3)
            .map(|k| (scale_in.left_eye_model[k] - scale_in.right_eye_model[k]).powi(2))
            .sum::<f64>()
            .sqrt();
    let mut translations: Vec<[f64; 3]> = fit.views.iter().map(|v| v.translation).collect();
    // Tüm görüntülerin ötelemesi aynı `s` ile ölçeklenir; köşeler yalnız bir kez.
    let mut t0 = translations[0];
    apply_scale(&mut fitted, &mut t0, est.scale);
    translations[0] = t0;
    for tr in translations.iter_mut().skip(1) {
        for v in tr.iter_mut() {
            *v *= est.scale;
        }
    }
    let scale_ms = lap(t);
    let scaled_dense = dense.dense_vertices(&fitted);
    stages.push((
        "estimate_scale",
        scale_ms,
        mean_error_mm(&scaled_dense, &truth_dense),
    ));
    stages.push(("densify_nose", densify_ms, f64::NAN));

    // Fit edilmiş (ölçeklenmiş) kameralar; maskeler ve düz normal haritaları.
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

    // 5. Burun ince ayarı (yoğun mesh, tüm görüntüler).
    let t = Instant::now();
    let mut dense_mesh = dense.subdivision.mesh.clone();
    dense_mesh.positions.clone_from(&scaled_dense);
    let nose_views: Vec<NoseView> = cams
        .iter()
        .zip(&case.views)
        .zip(&normals)
        .map(|((camera, v), normal)| NoseView {
            camera,
            silhouette: &v.silhouette,
            normal: Some(normal),
        })
        .collect();
    let nose = refine_nose(
        &dense_mesh,
        &dense.regions,
        &nose_views,
        &NoseRefineConfig::default(),
    )?;
    let nose_ms = lap(t);
    stages.push((
        "refine_nose",
        nose_ms,
        mean_error_mm(&nose.vertices, &truth_dense),
    ));

    // 6. Saç hacmi (silüetlerle).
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
    let hair = fit_hair_volume(
        &dense_mesh,
        &dense.regions,
        &hair_views,
        &HairConfig::default(),
    )?;
    let hair_ms = lap(t);
    let hair_err = mean_error_mm(&hair.vertices, &truth_dense);
    stages.push(("fit_hair_volume", hair_ms, hair_err));

    // 7. Dışa aktarma.
    let t = Instant::now();
    let split_mesh = topo.split_mesh(&model);
    let (glb_mesh, source_dense) = split_dense(
        model.faces(),
        &split_mesh,
        &topo.uv.source_vertex,
        &dense,
        &hair.vertices,
    )?;
    let scene = GlbScene {
        mesh: glb_mesh,
        texture: None,
        name: Some("face".to_owned()),
        extras: None,
    };
    write_glb_file(&out_dir.join("face.glb"), &scene)?;
    std::fs::write(out_dir.join("rig_dense.json"), dense.rig.to_json())?;

    let m_before = dense.rig.measurements(&scaled_dense);
    let m_after = dense.rig.measurements(&nose.vertices);
    let m_truth = dense.rig.measurements(&truth_dense);
    let source = match est.source {
        ScaleSource::Iris => "iris",
        ScaleSource::IpdPrior => "ipd_prior",
        ScaleSource::Combined => "combined",
        ScaleSource::KnownIpd => "known_ipd",
    };
    let measurements = format!(
        "{{\n  \"unit\": \"mm_deg\",\n  \"before_nose_refine\": {},\n  \"after_nose_refine\": {},\n  \
         \"ground_truth\": {},\n  \"scale\": {{\"scale\": {}, \"sigma_rel\": {}, \"source\": \"{}\", \
         \"estimated\": {}, \"iris_ipd_prior_scale\": {}, \"fit_ipd_mm\": {}}}\n}}\n",
        measurements_json(&m_before),
        measurements_json(&m_after),
        measurements_json(&m_truth),
        num(est.scale),
        num(est.sigma_rel),
        source,
        est.estimated,
        num(with_ipd_prior.scale),
        num(ipd_fit_mm)
    );
    std::fs::write(out_dir.join("measurements.json"), measurements)?;
    let export_ms = lap(t);
    stages.push(("export", export_ms, f64::NAN));

    let total_ms = lap(clock);
    let rows: Vec<String> = stages
        .iter()
        .map(|(name, ms, err)| {
            format!(
                "    {{\"stage\": \"{name}\", \"ms\": {}, \"mean_vertex_error_mm\": {}}}",
                num(*ms),
                num(*err)
            )
        })
        .collect();
    let report = format!(
        "{{\n  \"base_vertices\": {},\n  \"dense_vertices\": {},\n  \"glb_vertices\": {},\n  \
         \"total_ms\": {},\n  \"stages\": [\n{}\n  ]\n}}\n",
        model.vertex_count(),
        dense.subdivision.mesh.vertex_count(),
        source_dense.len(),
        num(total_ms),
        rows.join(",\n")
    );
    std::fs::write(out_dir.join("report.json"), report)?;

    println!("{:<18}{:>12}{:>16}", "stage", "time_ms", "mean_err_mm");
    for (name, ms, err) in &stages {
        let err = if err.is_finite() {
            format!("{err:.4}")
        } else {
            "-".to_owned()
        };
        println!("{name:<18}{ms:>12.1}{err:>16}");
    }
    println!(
        "scale {:.5} sigma_rel {:.4} source {source} estimated {}",
        est.scale, est.sigma_rel, est.estimated
    );
    if model_path.is_some() {
        println!(
            "iris+IPD prior scale {:.5} (fit IPD {ipd_fit_mm:.1} mm; real model, true scale is 1)",
            with_ipd_prior.scale
        );
    } else {
        println!(
            "iris+IPD prior scale {:.5} (fit IPD {ipd_fit_mm:.1} mm; synthetic model not human-sized; true scale is 1)",
            with_ipd_prior.scale
        );
    }
    println!(
        "nose sil rms {:.3} -> {:.3} px; hair sil rms {:.3} -> {:.3} px; hair face disp {} m",
        nose.silhouette_rms_before_px,
        nose.silhouette_rms_after_px,
        hair.silhouette_rms_before_px,
        hair.silhouette_rms_after_px,
        hair.face_max_displacement_m
    );
    println!(
        "vertices: base {} dense {} glb(split) {}; total {total_ms:.1} ms",
        model.vertex_count(),
        dense.subdivision.mesh.vertex_count(),
        source_dense.len()
    );
    println!("output: {}", out_dir.display());
    Ok(())
}
