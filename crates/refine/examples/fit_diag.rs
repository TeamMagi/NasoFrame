//! Fit teşhis örneği: gerçek `.nfm` modeliyle çok görüntülü fit hatasını
//! ham / katı hizalı / benzerlik hizalı / ölçek oranı olarak ayrıştırır.
//!
//! ```text
//! cargo run --release -p naso-refine --example fit_diag -- \
//!     --model models/flame/flame2023_open.nfm --seeds 3
//! ```
//!
//! Seçenekler: `--noise`, `--shape-reg`, `--expr-reg`, `--outer`, `--iters`,
//! `--stride`, `--uv-weight`, `--normal-weight`, `--silhouette-weight`,
//! `--no-dense`, `--from-truth`, `--only-truth`, `--label`. Rapor yalnızca sayı
//! yazar; köşe koordinatı/indeksi yazmaz.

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
    DensePrior, MultiViewConfig, MultiViewProblem, MultiViewState, QualityPreset,
    ResidualBreakdown, SyntheticConfig, ViewInput, ViewState, fit_multiview, make_dense_prior,
    make_multiview_case, refine_multiview,
};
use naso_render::Renderer;

type Res<T> = Result<T, Box<dyn Error>>;

fn vertex_errors_mm(a: &[[f64; 3]], b: &[[f64; 3]]) -> Vec<f64> {
    a.iter()
        .zip(b)
        .map(|(p, q)| 1000.0 * (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f64>().sqrt())
        .collect()
}

fn summarize(values: &mut [f64]) -> (f64, f64, f64) {
    values.sort_by(f64::total_cmp);
    let n = values.len() as f64;
    let mean = values.iter().sum::<f64>() / n;
    let median = values[values.len() / 2];
    let index = ((values.len() - 1) as f64 * 0.95).round() as usize;
    (mean, median, values[index])
}

fn apply(r: &[[f64; 3]; 3], t: [f64; 3], s: f64, p: &[f64; 3]) -> [f64; 3] {
    let mut out = t;
    for i in 0..3 {
        for j in 0..3 {
            out[i] += s * r[i][j] * p[j];
        }
    }
    out
}

/// Ham, katı hizalı ve benzerlik hizalı ortalama hatalar (mm) ve ölçek oranı.
fn decompose(est: &[[f64; 3]], truth: &[[f64; 3]]) -> (f64, f64, f64, f64) {
    let (raw, _, _) = summarize(&mut vertex_errors_mm(est, truth));
    let (r, t, _) = naso_mesh::rigid_align(est, truth, false);
    let rigid: Vec<[f64; 3]> = est.iter().map(|p| apply(&r, t, 1.0, p)).collect();
    let (rigid_mean, _, _) = summarize(&mut vertex_errors_mm(&rigid, truth));
    let (r, t, s) = naso_mesh::rigid_align(est, truth, true);
    let sim: Vec<[f64; 3]> = est.iter().map(|p| apply(&r, t, s, p)).collect();
    let (sim_mean, _, _) = summarize(&mut vertex_errors_mm(&sim, truth));
    (raw, rigid_mean, sim_mean, s)
}

struct Options {
    model: PathBuf,
    seeds: u64,
    noise: f64,
    shape_reg: f64,
    expr_reg: f64,
    outer: usize,
    iters: usize,
    stride: u32,
    uv_weight: Option<f64>,
    normal_weight: Option<f64>,
    silhouette_weight: Option<f64>,
    dense: bool,
    from_truth: bool,
    only_truth: bool,
    uv_check: bool,
    label: String,
}

fn parse() -> Res<Options> {
    let mut o = Options {
        model: PathBuf::new(),
        seeds: 1,
        noise: 1.0,
        shape_reg: 1e-2,
        expr_reg: 1e-2,
        outer: 3,
        iters: 60,
        stride: 8,
        uv_weight: None,
        normal_weight: None,
        silhouette_weight: None,
        dense: true,
        from_truth: false,
        only_truth: false,
        uv_check: false,
        label: String::new(),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} için değer yok"));
        match arg.as_str() {
            "--model" => o.model = PathBuf::from(value()?),
            "--seeds" => o.seeds = value()?.parse()?,
            "--noise" => o.noise = value()?.parse()?,
            "--shape-reg" => o.shape_reg = value()?.parse()?,
            "--expr-reg" => o.expr_reg = value()?.parse()?,
            "--outer" => o.outer = value()?.parse()?,
            "--iters" => o.iters = value()?.parse()?,
            "--stride" => o.stride = value()?.parse()?,
            "--uv-weight" => o.uv_weight = Some(value()?.parse()?),
            "--normal-weight" => o.normal_weight = Some(value()?.parse()?),
            "--silhouette-weight" => o.silhouette_weight = Some(value()?.parse()?),
            "--label" => o.label = value()?,
            "--no-dense" => o.dense = false,
            "--from-truth" => o.from_truth = true,
            "--only-truth" => o.only_truth = true,
            "--uv-check" => o.uv_check = true,
            other => return Err(format!("bilinmeyen argüman: {other}").into()),
        }
    }
    if o.model.as_os_str().is_empty() {
        return Err("--model zorunlu".into());
    }
    Ok(o)
}

fn rms(sq: f64, rows: usize) -> f64 {
    if rows == 0 {
        0.0
    } else {
        (sq / rows as f64).sqrt()
    }
}

fn main() -> Res<()> {
    let o = parse()?;
    let model = FaceModel::load(&o.model)?;
    let base = model.template_mesh();
    let anatomy = detect_anatomy(&base)?;
    let spec = RegionSpec::from_anatomy(&base, &anatomy);
    let regions = regions_from_geometry(&base, &spec);
    let refs = ReferenceVertices::from_anatomy(&anatomy);
    let topo = TopologyFile::build(&model, regions, refs)?;
    let rig = Rig::build_from_anatomy(&model, &topo, &anatomy)?;
    let split = cylindrical_uv_split(&base);
    let dense: DensifiedModel = densify_nose(&model, &topo, &rig, 1)?;

    let mut mv_cfg = MultiViewConfig::preset(QualityPreset::High, &model);
    mv_cfg.n_shape = model.shape_count().min(100);
    mv_cfg.n_expr = model.expr_count().min(50);
    mv_cfg.shape_reg = o.shape_reg;
    mv_cfg.expr_reg = o.expr_reg;
    mv_cfg.outer_iters = o.outer;
    mv_cfg.max_iters = o.iters;
    if let Some(d) = &mut mv_cfg.dense {
        d.stride = o.stride;
        if let Some(w) = o.uv_weight {
            d.uv_weight = w;
        }
        if let Some(w) = o.normal_weight {
            d.normal_weight = w;
        }
    }
    if let Some(w) = o.silhouette_weight {
        mv_cfg.silhouette_weight = w;
    }
    if !o.dense {
        mv_cfg.dense = None;
    }

    let mean_vertices = model.evaluate(&FaceParams::zeros(&model))?.vertices;
    let mean_dense = dense.dense_vertices(&mean_vertices);
    let nose = dense.regions.sets.get("nose").cloned().unwrap_or_default();

    for seed in 0..o.seeds {
        let scfg = SyntheticConfig {
            seed,
            pixel_noise: o.noise,
            shape_sigma: 1.0,
            expr_sigma: 0.5,
            shape_components: Some(mv_cfg.n_shape),
            expr_components: Some(mv_cfg.n_expr),
            ..SyntheticConfig::default()
        };
        let case = make_multiview_case(&model, &scfg, &[0.0, 40.0, -40.0]);
        let truth_dense = dense.dense_vertices(&case.views[0].true_vertices);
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
                width: scfg.width,
                height: scfg.height,
                landmarks_2d: &v.landmarks_2d,
                landmark_weights: Some(&weights[k]),
                silhouette: (mv_cfg.silhouette_weight > 0.0).then_some(v.silhouette.as_slice()),
                dense: o.dense.then_some(DensePrior {
                    width: scfg.width,
                    height: scfg.height,
                    uv: &uvs[k],
                    normal: Some(&normals[k]),
                    confidence: None,
                }),
            })
            .collect();

        let truth_state = MultiViewState {
            shape: case.truth_shape[..mv_cfg.n_shape].to_vec(),
            views: case
                .views
                .iter()
                .map(|v| ViewState {
                    rotation: v.camera.rotation,
                    translation: v.camera.translation,
                    expression: v.truth_expression[..mv_cfg.n_expr].to_vec(),
                })
                .collect(),
        };

        let prefix = if o.label.is_empty() {
            String::new()
        } else {
            format!("[{}] ", o.label)
        };

        if o.uv_check {
            let atlas = naso_fit::UvAtlas::new(&split)?;
            let view = &case.views[0];
            let mut mesh = split.mesh.clone();
            mesh.positions = split
                .source_vertex
                .iter()
                .map(|&source| view.true_vertices[source as usize])
                .collect();
            let render = naso_render::CpuRenderer.render(
                &mesh,
                &view.camera,
                &naso_render::RenderOptions {
                    want_normals: false,
                    want_uv: true,
                    ..naso_render::RenderOptions::default()
                },
            )?;
            let uvmap = render.uv.as_ref().ok_or("uv haritası yok")?;
            let (w, h) = (scfg.width as usize, scfg.height as usize);
            let stride = o.stride as usize;
            let mut total = 0_usize;
            let mut mismatch = 0_usize;
            let mut reproj = Vec::new();
            let mut dist3d = Vec::new();
            let mut y = stride / 2;
            while y < h {
                let mut x = stride / 2;
                while x < w {
                    x += stride;
                    let index = y * w + x - stride;
                    let uv = uvmap[index];
                    if !(uv[0].is_finite() && uv[1].is_finite()) {
                        continue;
                    }
                    let Some((face, bary)) =
                        atlas.locate_face([f64::from(uv[0]), f64::from(uv[1])])
                    else {
                        continue;
                    };
                    total += 1;
                    if render.face_id[index] as usize != face {
                        mismatch += 1;
                    }
                    let tri = split.mesh.faces[face];
                    let mut p = [0.0_f64; 3];
                    for (corner, weight) in tri.iter().zip(bary) {
                        for axis in 0..3 {
                            p[axis] += weight * mesh.positions[*corner as usize][axis];
                        }
                    }
                    if let Some((pixel, _)) = view.camera.project(p) {
                        let (px, py) = (index % w, index / w);
                        let dx = pixel[0] - (px as f64 + 0.5);
                        let dy = pixel[1] - (py as f64 + 0.5);
                        reproj.push((dx * dx + dy * dy).sqrt());
                    }
                    let z = f64::from(render.depth[index]);
                    if z.is_finite() && z > 0.0 {
                        let cam = [(index % w) as f64 + 0.5, (index / w) as f64 + 0.5, z];
                        let ray = [
                            (cam[0] - view.camera.cx) / view.camera.fx * z,
                            (cam[1] - view.camera.cy) / view.camera.fy * z,
                            z,
                        ];
                        let mut world = [0.0_f64; 3];
                        for i in 0..3 {
                            for j in 0..3 {
                                world[i] += view.camera.rotation[j][i]
                                    * (ray[j] - view.camera.translation[j]);
                            }
                        }
                        dist3d.push(
                            1000.0
                                * (0..3)
                                    .map(|k| (p[k] - world[k]).powi(2))
                                    .sum::<f64>()
                                    .sqrt(),
                        );
                    }
                }
                y += stride;
            }
            let reproj_stats = summarize(&mut reproj);
            let dist_stats = summarize(&mut dist3d);
            println!(
                "{prefix}uv-check: {total} örnek, yüz uyuşmazlığı {mismatch}, yeniden izdüşüm \
                 ort/medyan/p95 {:.3}/{:.3}/{:.3} px, 3B ort/medyan/p95 {:.3}/{:.3}/{:.3} mm",
                reproj_stats.0,
                reproj_stats.1,
                reproj_stats.2,
                dist_stats.0,
                dist_stats.1,
                dist_stats.2
            );
        }

        // Gerçek durumda artık bölünmesi: model/girdi tutarlılığı için.
        let problem = MultiViewProblem::new(&model, &case.embedding, &inputs, &mv_cfg)?;
        let contours = problem.select_contours(&truth_state)?;
        let truth = problem.residual_breakdown(&truth_state, &contours)?;
        let truth_cost = problem.cost(&truth_state, &contours)?;
        print_breakdown(&format!("{prefix}tohum {seed} gerçek"), &truth, truth_cost);
        if o.only_truth {
            continue;
        }

        let t = Instant::now();
        let result = if o.from_truth {
            refine_multiview(
                &model,
                &case.embedding,
                &inputs,
                &mv_cfg,
                truth_state.clone(),
            )?
        } else {
            fit_multiview(&model, &case.embedding, &inputs, &mv_cfg)?
        };
        let ms = t.elapsed().as_secs_f64() * 1e3;

        let mut params = FaceParams::zeros(&model);
        params.shape[..result.shape.len()].copy_from_slice(&result.shape);
        params.expression[..result.views[0].expression.len()]
            .copy_from_slice(&result.views[0].expression);
        let fitted = model.evaluate(&params)?.vertices;
        let fitted_dense = dense.dense_vertices(&fitted);

        let (raw, rigid, sim, scale) = decompose(&fitted_dense, &truth_dense);
        let nose_err = nose
            .iter()
            .map(|&i| {
                1000.0 * {
                    let (p, q) = (fitted_dense[i as usize], truth_dense[i as usize]);
                    (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f64>().sqrt()
                }
            })
            .sum::<f64>()
            / nose.len().max(1) as f64;
        let (mean_raw, mean_rigid, mean_sim, _) = decompose(&mean_dense, &truth_dense);
        let lmk: f64 =
            result.views.iter().map(|v| v.landmark_rms_px).sum::<f64>() / result.views.len() as f64;
        let sil: f64 = result
            .views
            .iter()
            .filter_map(|v| v.silhouette_rms_px)
            .sum::<f64>()
            / result.views.len().max(1) as f64;
        let truth_len = truth_state.shape.len();
        let beta: Vec<f64> = truth_state.shape.clone();
        let beta_fit = result.shape.clone();
        let beta_cos = {
            let dot: f64 = beta.iter().zip(&beta_fit).map(|(a, b)| a * b).sum();
            let na = beta.iter().map(|a| a * a).sum::<f64>().sqrt();
            let nb = beta_fit.iter().map(|a| a * a).sum::<f64>().sqrt();
            if na > 0.0 && nb > 0.0 {
                dot / (na * nb)
            } else {
                0.0
            }
        };
        println!(
            "{prefix}tohum {seed}: ham {raw:.3} mm, katı {rigid:.3}, benzerlik {sim:.3}, \
             ölçek {scale:.4}, burun {nose_err:.3}, ortalama-yüz {mean_raw:.3}/{mean_rigid:.3}/\
             {mean_sim:.3}, süre {ms:.0} ms, adım {}, yakınsadı {}, landmark rms {lmk:.3} px, \
             silüet rms {sil:.3} px, |β| {:.2}/{:.2}, cos {beta_cos:.3}, n {truth_len}",
            result.iterations,
            result.converged,
            beta.iter().map(|a| a * a).sum::<f64>().sqrt(),
            beta_fit.iter().map(|a| a * a).sum::<f64>().sqrt()
        );
    }
    Ok(())
}

fn print_breakdown(label: &str, b: &ResidualBreakdown, cost: f64) {
    println!(
        "{label}: maliyet {cost:.3}; landmark {:.3} px ({}), silüet {:.3} px ({}), \
         yoğun UV {:.3} px ({}), normal {:.4} ({}), düzenleyici {:.3} ({})",
        rms(b.landmark_sq, b.landmark_rows),
        b.landmark_rows,
        rms(b.silhouette_sq, b.silhouette_rows),
        b.silhouette_rows,
        rms(b.dense_uv_sq, b.dense_uv_rows),
        b.dense_uv_rows,
        rms(b.dense_normal_sq, b.dense_normal_rows),
        b.dense_normal_rows,
        rms(b.reg_sq, b.reg_rows),
        b.reg_rows
    );
}
