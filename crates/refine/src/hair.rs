//! Saç hacmi: saçlı deri köşelerini normal boyunca dışa öteleyerek silüet
//! hatasını düşürür; yüz bölgesi değişmez.
//!
//! # Model
//!
//! Bilinmeyenler, serbest köşeler (`scalp` ∪ `band_rings` halka bant, `face`
//! çıkarılmış) için skaler ofset `h_v` (metre, **şablonun** köşe normali
//! boyunca; normaller sabit tutulur, böylece Jacobian tam kalır). Diğer
//! köşelerde `h = 0` sabittir; `face` köşeleri bu yüzden kesinlikle yerinde
//! kalır ve düzgünlük terimi için Dirichlet sınırı gibi davranır (ofset banttan
//! yüze doğru yumuşakça sıfıra iner).
//!
//! Artıklar:
//! 1. Silüet: kontur köşeleri için `DT(proj(X + h·n))`; `DT`, hedef maskenin
//!    sınırına işaretsiz uzaklıktır. Jacobian `∇DT · ∂proj/∂p · R·n`.
//! 2. Düzgünlük: `sqrt(λ_s)·(L h)`, `L` uniform Laplacian (tüm satırlar).
//! 3. Küçüklük: `sqrt(λ_0)·h`.
//! 4. İç/dış: projeksiyonu hedef maskenin dışına düşen kontur köşesinin silüet
//!    artığı `sqrt(1 + λ_out)` ile çarpılır (eşdeğeri `sqrt(λ_out)·DT` ek
//!    artığıdır); mesh silüeti hedefi aşarsa daha sert geri çekilir.
//!
//! # Kısıt `0 ≤ h ≤ max_offset`
//!
//! Projeksiyon: her LM adımından sonra `h` aralığa kırpılır ve adım yalnız
//! maliyeti düşürüyorsa kabul edilir. (Log-parametre `h = 0`'ı hiç temsil
//! edemez; bilinmeyen "ofset yok" çözümünü bozardı.)
//!
//! # Çözücü
//!
//! Her silüet artığı yalnız kendi köşesinin `h`'sine bağlıdır (`JᵀJ`
//! köşegen), düzgünlük terimi seyrektir; ancak normal denklemler yoğun
//! (`m × m`, Cholesky) kurulur. FLAME'de `m ≈ 1500` için 1500² ≈ 18 MB ve
//! adım başına ~10⁹ flop'tur; kabul edilebilir kabul edildi. Dış döngü her
//! turda mevcut ofsetli mesh'i render edip kontur köşelerini yeniden seçer.

use nalgebra::{Cholesky, DMatrix, DVector};
use naso_facemodel::topology::Regions;
use naso_mesh::{TriMesh, uniform_laplacian};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

use crate::RefineError;
use crate::field::{DistanceField, vertex_residual};

/// Kontur seçimi: mesh silüet sınırına bu uzaklıktan (piksel) yakın köşeler.
const CONTOUR_PX: f64 = 1.0;

/// Saç hacmi yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct HairConfig {
    /// En büyük ofset (metre); `0 ≤ h ≤ max_offset_m`.
    pub max_offset_m: f64,
    /// Düzgünlük ağırlığı `λ_s` (artık `sqrt(λ_s)·(L h)`).
    pub smooth_weight: f64,
    /// Küçüklük ağırlığı `λ_0` (artık `sqrt(λ_0)·h`).
    pub small_weight: f64,
    /// Hedef maskenin dışına düşen kontur köşesi için ek ağırlık `λ_out`.
    pub outside_weight: f64,
    /// `scalp` bölgesinin yüze/boyuna doğru genişletildiği halka sayısı.
    pub band_rings: usize,
    /// Dış döngü (kontur yeniden seçimi) sayısı.
    pub outer_iters: usize,
    /// Dış tur başına en fazla LM adımı.
    pub max_iters: usize,
}

impl Default for HairConfig {
    fn default() -> Self {
        Self {
            max_offset_m: 0.06,
            smooth_weight: 5.0e3,
            small_weight: 1.0e2,
            outside_weight: 3.0,
            band_rings: 2,
            outer_iters: 4,
            max_iters: 40,
        }
    }
}

/// Bir görüntü: sabit kamera ve hedef (kafa + saç) silüet maskesi.
#[derive(Debug, Clone, Copy)]
pub struct HairView<'a> {
    /// Kamera (fit'ten gelen sabit `R`, `t`).
    pub camera: &'a Camera,
    /// Hedef silüet maskesi (`width·height`, sıfırdan farklı = içeride).
    pub silhouette: &'a [u8],
}

/// Saç hacmi sonucu.
#[derive(Debug, Clone, PartialEq)]
pub struct HairResult {
    /// Tüm köşeler için ofset (metre); serbest olmayan köşelerde (yüz dahil) 0.
    pub offsets: Vec<f64>,
    /// Ofsetli köşe konumları `X + h·n`.
    pub vertices: Vec<[f64; 3]>,
    /// Başlangıçta kontur köşelerinin silüet artığı rms'i (piksel).
    pub silhouette_rms_before_px: f64,
    /// Sonda (konturlar yeniden seçilerek) silüet artığı rms'i (piksel).
    pub silhouette_rms_after_px: f64,
    /// `face` köşelerinin en büyük yer değiştirmesi (metre); tam 0 olmalı.
    pub face_max_displacement_m: f64,
}

/// Bir kontur gözlemi: görüntü `view`, serbest değişken `var`.
#[derive(Debug, Clone, Copy)]
struct Observation {
    view: usize,
    var: usize,
}

/// Çözücü bağlamı.
struct Problem<'a> {
    cams: Vec<&'a Camera>,
    targets: Vec<DistanceField>,
    base: &'a [[f64; 3]],
    normals: Vec<[f64; 3]>,
    free: Vec<usize>,
    /// `λ_s·LfᵀLf + λ_0·I`.
    reg: DMatrix<f64>,
    /// `Lf` satırları: `(değişken, değer)` çiftleri.
    lap_rows: Vec<Vec<(usize, f64)>>,
    smooth: f64,
    small: f64,
    out_scale: f64,
}

impl Problem<'_> {
    /// Verilen gözlemlerle silüet artık kareleri toplamı, köşegen `JᵀJ` ve `Jᵀr`.
    fn data_terms(&self, h: &DVector<f64>, obs: &[Observation]) -> (f64, Vec<f64>, Vec<f64>) {
        let m = self.free.len();
        let mut diag = vec![0.0; m];
        let mut grad = vec![0.0; m];
        let mut cost = 0.0;
        for o in obs {
            let v = self.free[o.var];
            let Some(r) = vertex_residual(
                self.cams[o.view],
                &self.targets[o.view],
                self.base[v],
                self.normals[v],
                h[o.var],
            ) else {
                continue;
            };
            let w2 = if r.outside { self.out_scale } else { 1.0 };
            cost += w2 * r.value * r.value;
            diag[o.var] += w2 * r.derivative * r.derivative;
            grad[o.var] += w2 * r.value * r.derivative;
        }
        (cost, diag, grad)
    }

    /// Toplam maliyet `Σ r²` (düzenleme dahil).
    fn total_cost(&self, h: &DVector<f64>, obs: &[Observation]) -> f64 {
        let (data, _, _) = self.data_terms(h, obs);
        let mut smooth = 0.0;
        for row in &self.lap_rows {
            let s: f64 = row.iter().map(|&(c, w)| w * h[c]).sum();
            smooth += s * s;
        }
        data + self.smooth * smooth + self.small * h.norm_squared()
    }

    /// Mevcut ofsetlerle kontur gözlemlerini seçer ve rms (piksel) hesaplar.
    fn select_contours(
        &self,
        mesh: &mut TriMesh,
        h: &DVector<f64>,
    ) -> Result<(Vec<Observation>, f64), RefineError> {
        for (var, &v) in self.free.iter().enumerate() {
            let n = self.normals[v];
            mesh.positions[v] = [
                self.base[v][0] + h[var] * n[0],
                self.base[v][1] + h[var] * n[1],
                self.base[v][2] + h[var] * n[2],
            ];
        }
        let opts = RenderOptions {
            want_normals: false,
            want_uv: false,
            ..RenderOptions::default()
        };
        let mut obs = Vec::new();
        let mut sum = 0.0;
        let mut count = 0usize;
        for (k, cam) in self.cams.iter().enumerate() {
            let out = CpuRenderer.render(mesh, cam, &opts)?;
            let Some(own) = DistanceField::new(&out.silhouette, out.width, out.height) else {
                continue;
            };
            for (var, &v) in self.free.iter().enumerate() {
                let Some((pixel, _)) = cam.project(mesh.positions[v]) else {
                    continue;
                };
                let Some((dist, _)) = own.sample(pixel[0], pixel[1]) else {
                    continue;
                };
                if dist > CONTOUR_PX {
                    continue;
                }
                let n = self.normals[v];
                let Some(r) = vertex_residual(cam, &self.targets[k], self.base[v], n, h[var])
                else {
                    continue;
                };
                sum += r.value * r.value;
                count += 1;
                obs.push(Observation { view: k, var });
            }
        }
        let rms = if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt()
        };
        Ok((obs, rms))
    }

    /// Verilen kontur kümesi için kırpmalı LM.
    fn solve(
        &self,
        h: &mut DVector<f64>,
        obs: &[Observation],
        max_iters: usize,
        max_offset: f64,
    ) -> Result<(), RefineError> {
        let m = h.len();
        let mut mu = 1e-2;
        let mut cost = self.total_cost(h, obs);
        for _ in 0..max_iters {
            let (_, diag, data_grad) = self.data_terms(h, obs);
            let reg_grad = &self.reg * &*h;
            let grad = DVector::from_fn(m, |i, _| data_grad[i] + reg_grad[i]);
            let mut accepted = false;
            for _ in 0..30 {
                let mut a = self.reg.clone();
                for i in 0..m {
                    let d = a[(i, i)] + diag[i];
                    a[(i, i)] = d + mu * d.max(1e-9);
                }
                let Some(chol) = Cholesky::new(a) else {
                    mu *= 10.0;
                    continue;
                };
                let step = chol.solve(&(-&grad));
                let trial = DVector::from_fn(m, |i, _| (h[i] + step[i]).clamp(0.0, max_offset));
                let trial_cost = self.total_cost(&trial, obs);
                if trial_cost.is_finite() && trial_cost < cost {
                    let moved = (&trial - &*h).amax();
                    let gain = cost - trial_cost;
                    *h = trial;
                    let prev = cost;
                    cost = trial_cost;
                    mu = (mu / 3.0).max(1e-9);
                    accepted = true;
                    if moved < 1e-7 || gain < 1e-10 * prev.max(1e-12) {
                        return Ok(());
                    }
                    break;
                }
                mu *= 4.0;
                if mu > 1e12 {
                    break;
                }
            }
            if !accepted {
                return Ok(());
            }
        }
        Ok(())
    }
}

/// Saç hacmini fit eder.
///
/// `views` en az bir görüntü içermeli, her maske `camera.width·camera.height`
/// uzunluğunda ve sınır içermeli; `regions.sets["scalp"]` boş olmamalı.
/// Köşe sırası ve yüz/topoloji korunur; çıktı `vertices` yalnız serbest
/// köşelerde değişir.
pub fn fit_hair_volume(
    mesh: &TriMesh,
    regions: &Regions,
    views: &[HairView],
    cfg: &HairConfig,
) -> Result<HairResult, RefineError> {
    if views.is_empty() {
        return Err(RefineError::NoViews);
    }
    let finite_nonneg = |x: f64| x.is_finite() && x >= 0.0;
    if !(cfg.max_offset_m.is_finite() && cfg.max_offset_m > 0.0) {
        return Err(RefineError::InvalidConfig("max_offset_m > 0 olmalı"));
    }
    if !(finite_nonneg(cfg.smooth_weight)
        && finite_nonneg(cfg.small_weight)
        && finite_nonneg(cfg.outside_weight))
    {
        return Err(RefineError::InvalidConfig(
            "ağırlıklar sonlu ve negatif olmayan olmalı",
        ));
    }
    mesh.validate()?;
    let n = mesh.vertex_count();
    if regions.vertex_count != n {
        return Err(RefineError::RegionMismatch {
            regions: regions.vertex_count,
            mesh: n,
        });
    }

    let mut targets = Vec::with_capacity(views.len());
    for (k, view) in views.iter().enumerate() {
        view.camera.validate()?;
        let expected = view.camera.width as usize * view.camera.height as usize;
        if view.silhouette.len() != expected {
            return Err(RefineError::MaskSize {
                view: k,
                expected,
                got: view.silhouette.len(),
            });
        }
        let field = DistanceField::new(view.silhouette, view.camera.width, view.camera.height)
            .ok_or(RefineError::NoBoundary { view: k })?;
        targets.push(field);
    }

    // Serbest köşeler: (scalp ∪ bant) \ face.
    if regions.sets.get("scalp").is_none_or(Vec::is_empty) {
        return Err(RefineError::NoScalp("scalp bölgesi yok veya boş"));
    }
    let mut grown = regions.clone();
    grown.grow(mesh, "scalp", cfg.band_rings);
    let face_mask = regions.mask("face").unwrap_or_else(|| vec![false; n]);
    let free: Vec<usize> = grown.sets["scalp"]
        .iter()
        .map(|&v| v as usize)
        .filter(|&v| !face_mask[v])
        .collect();
    if free.is_empty() {
        return Err(RefineError::NoScalp("serbest köşe kalmadı"));
    }
    let m = free.len();
    let mut var_of = vec![usize::MAX; n];
    for (i, &v) in free.iter().enumerate() {
        var_of[v] = i;
    }

    // Uniform Laplacian satırları (serbest sütunlarla kısıtlı) ve LfᵀLf.
    let lap = uniform_laplacian(mesh);
    let mut full_rows: Vec<Vec<(usize, f64)>> = vec![Vec::new(); n];
    for &(r, c, w) in &lap.triplets {
        let var = var_of[c as usize];
        if var != usize::MAX {
            full_rows[r as usize].push((var, w));
        }
    }
    let lap_rows: Vec<Vec<(usize, f64)>> =
        full_rows.into_iter().filter(|r| !r.is_empty()).collect();
    let mut reg = DMatrix::<f64>::zeros(m, m);
    for row in &lap_rows {
        for &(i, wi) in row {
            for &(j, wj) in row {
                reg[(i, j)] += cfg.smooth_weight * wi * wj;
            }
        }
    }
    for i in 0..m {
        reg[(i, i)] += cfg.small_weight;
    }

    let normals = mesh.compute_vertex_normals();
    let problem = Problem {
        cams: views.iter().map(|v| v.camera).collect(),
        targets,
        base: &mesh.positions,
        normals,
        free: free.clone(),
        reg,
        lap_rows,
        smooth: cfg.smooth_weight,
        small: cfg.small_weight,
        out_scale: 1.0 + cfg.outside_weight,
    };

    let mut work = mesh.clone();
    let mut h = DVector::<f64>::zeros(m);
    let (mut obs, rms_before) = problem.select_contours(&mut work, &h)?;
    for _ in 0..cfg.outer_iters {
        if obs.is_empty() {
            break;
        }
        problem.solve(&mut h, &obs, cfg.max_iters, cfg.max_offset_m)?;
        obs = problem.select_contours(&mut work, &h)?.0;
    }
    let (_, rms_after) = problem.select_contours(&mut work, &h)?;

    let mut offsets = vec![0.0; n];
    let mut vertices = mesh.positions.clone();
    for (var, &v) in free.iter().enumerate() {
        offsets[v] = h[var];
        let nv = problem.normals[v];
        for a in 0..3 {
            vertices[v][a] += h[var] * nv[a];
        }
    }
    let mut face_max = 0.0_f64;
    for (v, is_face) in face_mask.iter().enumerate() {
        if *is_face {
            let d = (0..3)
                .map(|a| (vertices[v][a] - mesh.positions[v][a]).powi(2))
                .sum::<f64>()
                .sqrt();
            face_max = face_max.max(d);
        }
    }

    Ok(HairResult {
        offsets,
        vertices,
        silhouette_rms_before_px: rms_before,
        silhouette_rms_after_px: rms_after,
        face_max_displacement_m: face_max,
    })
}
