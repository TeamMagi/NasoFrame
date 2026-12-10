//! Burun ince ayarı: parametrik fit'in ifade edemediği kişiye özel burun
//! detayını köşe ofsetleriyle yakalar (silüet + normal + Laplacian).
//!
//! # Model
//!
//! Serbest köşeler `nose` bölgesi ve `band_rings` halkalık banttır. Bilinmeyen,
//! serbest köşe başına işaretli skaler ofset `h_v` (metre) olup **başlangıç
//! mesh'inin** köşe normali `n_v` boyunca uygulanır (normaller sabit; Jacobian
//! tam kalır). Serbest olmayan köşelerde `h = 0` sabittir (Dirichlet): bu
//! köşeler kesinlikle yerinde kalır ve düzgünlük terimi için sınır görevi görür;
//! ofset banttan dışarıya yumuşakça sıfıra iner.
//!
//! # Artıklar (kamera sabit)
//!
//! 1. Silüet: serbest kümedeki kontur köşeleri (mevcut mesh'in render dış
//!    hattına ≤ 1 px) için `sqrt(w_s)·DT(proj(X + h·n))`; projeksiyonu hedef
//!    maskenin dışına düşenler `sqrt(1 + λ_out)` ile çarpılır. Jacobian
//!    `∇DT · ∂proj/∂p · R·n` ([`vertex_residual`]).
//! 2. Normal (isteğe bağlı): mevcut mesh render edilir; yüzü serbest kümeye
//!    dokunan piksellerden `stride` ile örnek alınır, `r = w_n·(R·n_f(X+h·n) −
//!    n_pred)` (kamera koordinatı, 3 artık). Üçgen normali `n_f =
//!    normalize((b−a)×(c−a))`; `c = e1×e2` için `dc = −[e2]× de1 + [e1]× de2`,
//!    `dn = (I − n nᵀ)/|c| · dc`, `∂X/∂h = n_v` ([`normal_residual`]).
//!    Hedefle normali 60°'den fazla ayrılan örnekler (başka yüze/yüzeye düşmüş)
//!    dışlanır.
//! 3. Cotangent Laplacian düzgünlüğü (başlangıç mesh'inde): `sqrt(λ_s)·(L h)`,
//!    `h` yalnız serbest köşelerde dolu, diğerleri 0.
//! 4. Küçüklük: `sqrt(λ_0)·h`.
//!
//! # Ofset sınırı `|h| ≤ max_offset_m`
//!
//! Hair'deki gibi **projeksiyon**: her LM adımının denemesi aralığa kırpılır ve
//! adım yalnız (kırpılmış nokta için) toplam maliyeti düşürüyorsa kabul edilir.
//! Ceza terimi sınırı yumuşak bırakırdı; sert sınır sözleşmesi (`|h| ≤ max`)
//! tam sağlanır.
//!
//! # Çözücü
//!
//! LM; normal denklemler yoğun (`m × m`, Cholesky). Silüet `JᵀJ` köşegen,
//! normal `JᵀJ` yüz başına ≤ 3×3 blok, düzgünlük seyrek (yoğun toplanır).
//! Dış döngü her turda mevcut ofsetli mesh'i render edip kontur köşelerini ve
//! normal örneklerini yeniden seçer.

use std::collections::BTreeMap;

use nalgebra::{Cholesky, DMatrix, DVector, Matrix3, Vector3};
use naso_facemodel::topology::Regions;
use naso_mesh::{TriMesh, cotangent_laplacian};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

use crate::RefineError;
use crate::field::{DistanceField, vertex_residual};

/// Kontur seçimi: mesh silüet sınırına bu uzaklıktan (piksel) yakın köşeler.
const CONTOUR_PX: f64 = 1.0;

/// Normal örneği dışlama eşiği: `cos(60°)`.
const NORMAL_GATE_COS: f64 = 0.5;

/// Burun ince ayar yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct NoseRefineConfig {
    /// En büyük ofset büyüklüğü (metre); `|h| ≤ max_offset_m`.
    pub max_offset_m: f64,
    /// `nose` bölgesinin genişletildiği halka sayısı (bant).
    pub band_rings: usize,
    /// Silüet artığı ağırlığı `w_s` (artık `w_s·DT`).
    pub silhouette_weight: f64,
    /// Normal artığı ağırlığı `w_n`; `0` terimi kapatır.
    pub normal_weight: f64,
    /// Normal örnekleme adımı (piksel, ≥ 1).
    pub normal_stride: u32,
    /// Düzgünlük ağırlığı `λ_s` (artık `sqrt(λ_s)·(L h)`).
    pub smooth_weight: f64,
    /// Küçüklük ağırlığı `λ_0` (artık `sqrt(λ_0)·h`).
    pub small_weight: f64,
    /// Hedef maskenin dışına düşen kontur köşesi için ek ağırlık `λ_out`.
    pub outside_weight: f64,
    /// Dış döngü (kontur/normal yeniden seçimi) sayısı.
    pub outer_iters: usize,
    /// Dış tur başına en fazla LM adımı.
    pub max_iters: usize,
}

impl Default for NoseRefineConfig {
    fn default() -> Self {
        Self {
            max_offset_m: 0.004,
            band_rings: 2,
            silhouette_weight: 1.0,
            normal_weight: 4.0,
            normal_stride: 1,
            smooth_weight: 1.0e4,
            small_weight: 1.0e2,
            outside_weight: 3.0,
            outer_iters: 4,
            max_iters: 30,
        }
    }
}

/// Bir görüntü: sabit kamera, hedef silüet ve isteğe bağlı normal haritası.
#[derive(Debug, Clone, Copy)]
pub struct NoseView<'a> {
    /// Kamera (fit'ten gelen sabit `R`, `t`).
    pub camera: &'a Camera,
    /// Hedef silüet maskesi (`width·height`, sıfırdan farklı = içeride).
    pub silhouette: &'a [u8],
    /// Kamera koordinatında birim normal haritası (`width·height`);
    /// geçersiz piksel `[0, 0, 0]` veya sonlu olmayan.
    pub normal: Option<&'a [[f32; 3]]>,
}

/// Burun ince ayar sonucu.
#[derive(Debug, Clone, PartialEq)]
pub struct NoseRefineResult {
    /// Tüm köşeler için ofset (metre); serbest olmayan köşelerde 0.
    pub offsets: Vec<f64>,
    /// Ofsetli köşe konumları `X + h·n`.
    pub vertices: Vec<[f64; 3]>,
    /// Başlangıçta kontur köşelerinin silüet artığı rms'i (piksel).
    pub silhouette_rms_before_px: f64,
    /// Sonda (konturlar yeniden seçilerek) silüet artığı rms'i (piksel).
    pub silhouette_rms_after_px: f64,
    /// Başlangıç normal açı hatası rms'i (derece); normal haritası yoksa `None`.
    pub normal_rms_before_deg: Option<f64>,
    /// Sondaki normal açı hatası rms'i (derece); normal haritası yoksa `None`.
    pub normal_rms_after_deg: Option<f64>,
    /// Serbest kümenin (nose + bant) dışındaki köşelerin en büyük yer
    /// değiştirmesi (metre); tam 0 olmalı.
    pub outside_region_max_displacement_m: f64,
}

/// Normal artığı ve Jacobian'ı ([`normal_residual`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NormalResidual {
    /// `R·n_f(X + h·n) − n_hedef` (kamera koordinatı).
    pub value: [f64; 3],
    /// `jacobian[k] = ∂value/∂h_k` (3 bileşen), `k` üçgenin k. köşesi.
    pub jacobian: [[f64; 3]; 3],
}

/// Tek üçgenin normal artığı ve `h`'ye analitik türevi.
///
/// `corners`: köşelerin başlangıç konumları, `dirs`: köşe ofset yönleri
/// (serbest olmayan köşede `h = 0` verilir), `h`: köşe ofsetleri. Üçgen
/// dejeneree `None`.
pub fn normal_residual(
    camera: &Camera,
    corners: [[f64; 3]; 3],
    dirs: [[f64; 3]; 3],
    h: [f64; 3],
    target: [f64; 3],
) -> Option<NormalResidual> {
    let p: [Vector3<f64>; 3] =
        std::array::from_fn(|k| Vector3::from(corners[k]) + h[k] * Vector3::from(dirs[k]));
    let e1 = p[1] - p[0];
    let e2 = p[2] - p[0];
    let c = e1.cross(&e2);
    let len = c.norm();
    if !len.is_finite() || len < 1e-18 {
        return None;
    }
    let n = c / len;
    let proj = (Matrix3::identity() - n * n.transpose()) / len;
    let d_b = proj * (-skew(&e2));
    let d_c = proj * skew(&e1);
    let d_a = -(d_b + d_c);
    let rot = Matrix3::from_fn(|i, j| camera.rotation[i][j]);
    let value = rot * n - Vector3::from(target);
    let jacobian = std::array::from_fn(|k| {
        let dn = match k {
            0 => d_a,
            1 => d_b,
            _ => d_c,
        };
        let col = rot * dn * Vector3::from(dirs[k]);
        [col[0], col[1], col[2]]
    });
    Some(NormalResidual {
        value: [value[0], value[1], value[2]],
        jacobian,
    })
}

/// Çapraz çarpım matrisi `[v]×`.
fn skew(v: &Vector3<f64>) -> Matrix3<f64> {
    Matrix3::new(0.0, -v[2], v[1], v[2], 0.0, -v[0], -v[1], v[0], 0.0)
}

/// Bir kontur gözlemi: görüntü `view`, serbest değişken `var`.
#[derive(Debug, Clone, Copy)]
struct Observation {
    view: usize,
    var: usize,
}

/// Bir normal örneği: yüz, hedef normal ve köşelerin değişken indeksleri.
#[derive(Debug, Clone, Copy)]
struct NormalSample {
    view: usize,
    face: usize,
    /// Aynı yüze düşen piksellerin hedef normal ortalaması.
    target: [f64; 3],
    /// Aynı yüze düşen piksel sayısı (artık ağırlığı).
    count: f64,
    vars: [usize; 3],
}

/// Normal denklem parçaları: `(JᵀJ, Jᵀr)`.
type NormalEquations = (DMatrix<f64>, DVector<f64>);

/// Çözücü bağlamı.
struct Problem<'a> {
    cams: Vec<&'a Camera>,
    targets: Vec<DistanceField>,
    normal_maps: Vec<Option<&'a [[f32; 3]]>>,
    base: &'a [[f64; 3]],
    faces: &'a [[u32; 3]],
    normals: Vec<[f64; 3]>,
    free: Vec<usize>,
    var_of: Vec<usize>,
    /// `λ_s·LfᵀLf + λ_0·I`.
    reg: DMatrix<f64>,
    lap_rows: Vec<Vec<(usize, f64)>>,
    cfg: NoseRefineConfig,
    out_scale: f64,
}

impl Problem<'_> {
    /// Yüzün köşe konumları, yönleri ve ofsetleri (serbest değilse `h = 0`).
    fn face_inputs(
        &self,
        face: usize,
        vars: &[usize; 3],
        h: &DVector<f64>,
    ) -> ([[f64; 3]; 3], [[f64; 3]; 3], [f64; 3]) {
        let f = self.faces[face];
        let corners = std::array::from_fn(|k| self.base[f[k] as usize]);
        let dirs = std::array::from_fn(|k| self.normals[f[k] as usize]);
        let hh = std::array::from_fn(|k| {
            if vars[k] == usize::MAX {
                0.0
            } else {
                h[vars[k]]
            }
        });
        (corners, dirs, hh)
    }

    /// Veri maliyeti; `jac` ise normal denklem parçaları (`JᵀJ`, `Jᵀr`) da döner.
    fn data_terms(
        &self,
        h: &DVector<f64>,
        obs: &[Observation],
        samples: &[NormalSample],
        jac: bool,
    ) -> (f64, Option<NormalEquations>) {
        let m = self.free.len();
        let mut acc = jac.then(|| (DMatrix::<f64>::zeros(m, m), DVector::<f64>::zeros(m)));
        let mut cost = 0.0;
        let ws2 = self.cfg.silhouette_weight * self.cfg.silhouette_weight;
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
            let w2 = ws2 * if r.outside { self.out_scale } else { 1.0 };
            cost += w2 * r.value * r.value;
            if let Some((a, g)) = acc.as_mut() {
                a[(o.var, o.var)] += w2 * r.derivative * r.derivative;
                g[o.var] += w2 * r.value * r.derivative;
            }
        }
        let wn2 = self.cfg.normal_weight * self.cfg.normal_weight;
        for s in samples {
            let (corners, dirs, hh) = self.face_inputs(s.face, &s.vars, h);
            let Some(r) = normal_residual(self.cams[s.view], corners, dirs, hh, s.target) else {
                continue;
            };
            let wn2 = wn2 * s.count;
            cost += wn2 * r.value.iter().map(|x| x * x).sum::<f64>();
            if let Some((a, g)) = acc.as_mut() {
                for ka in 0..3 {
                    let (va, ja) = (s.vars[ka], r.jacobian[ka]);
                    if va == usize::MAX {
                        continue;
                    }
                    g[va] += wn2 * dot3(ja, r.value);
                    for kb in 0..3 {
                        let vb = s.vars[kb];
                        if vb != usize::MAX {
                            a[(va, vb)] += wn2 * dot3(ja, r.jacobian[kb]);
                        }
                    }
                }
            }
        }
        (cost, acc)
    }

    /// Toplam maliyet `Σ r²` (düzenleme dahil).
    fn total_cost(&self, h: &DVector<f64>, obs: &[Observation], samples: &[NormalSample]) -> f64 {
        let (data, _) = self.data_terms(h, obs, samples, false);
        let mut smooth = 0.0;
        for row in &self.lap_rows {
            let s: f64 = row.iter().map(|&(c, w)| w * h[c]).sum();
            smooth += s * s;
        }
        data + self.cfg.smooth_weight * smooth + self.cfg.small_weight * h.norm_squared()
    }

    /// Mevcut ofsetlerle mesh'i günceller (`work`).
    fn displace(&self, work: &mut TriMesh, h: &DVector<f64>) {
        for (var, &v) in self.free.iter().enumerate() {
            let n = self.normals[v];
            work.positions[v] = std::array::from_fn(|a| self.base[v][a] + h[var] * n[a]);
        }
    }

    /// Kontur gözlemlerini ve normal örneklerini seçer; rms'leri hesaplar.
    #[allow(clippy::type_complexity)]
    fn select(
        &self,
        work: &mut TriMesh,
        h: &DVector<f64>,
    ) -> Result<(Vec<Observation>, f64, Vec<NormalSample>, Option<f64>), RefineError> {
        self.displace(work, h);
        let opts = RenderOptions {
            want_normals: false,
            want_uv: false,
            ..RenderOptions::default()
        };
        let face_n = work.face_normals();
        let touches: Vec<bool> = self
            .faces
            .iter()
            .map(|f| f.iter().any(|&v| self.var_of[v as usize] != usize::MAX))
            .collect();
        let stride = self.cfg.normal_stride.max(1);
        let mut obs = Vec::new();
        let (mut sum, mut count) = (0.0, 0usize);
        let mut grouped: BTreeMap<(usize, usize), ([f64; 3], f64)> = BTreeMap::new();
        let (mut nsum, mut ncount) = (0.0, 0usize);
        for (k, cam) in self.cams.iter().enumerate() {
            let out = CpuRenderer.render(work, cam, &opts)?;
            if let Some(own) = DistanceField::new(&out.silhouette, out.width, out.height) {
                for (var, &v) in self.free.iter().enumerate() {
                    let Some((pixel, _)) = cam.project(work.positions[v]) else {
                        continue;
                    };
                    let Some((dist, _)) = own.sample(pixel[0], pixel[1]) else {
                        continue;
                    };
                    if dist > CONTOUR_PX {
                        continue;
                    }
                    let Some(r) = vertex_residual(
                        cam,
                        &self.targets[k],
                        self.base[v],
                        self.normals[v],
                        h[var],
                    ) else {
                        continue;
                    };
                    sum += r.value * r.value;
                    count += 1;
                    obs.push(Observation { view: k, var });
                }
            }
            let Some(map) = self.normal_maps[k] else {
                continue;
            };
            let (w, ht) = (out.width as usize, out.height as usize);
            let rot = &cam.rotation;
            let mut y = (stride / 2) as usize;
            while y < ht {
                let mut x = (stride / 2) as usize;
                while x < w {
                    let idx = y * w + x;
                    x += stride as usize;
                    let fid = out.face_id[idx];
                    if fid == u32::MAX || !touches[fid as usize] {
                        continue;
                    }
                    let t = map[idx].map(f64::from);
                    let tl = dot3(t, t);
                    if !t.iter().all(|v| v.is_finite()) || tl <= 0.25 {
                        continue;
                    }
                    let tn = t.map(|v| v / tl.sqrt());
                    let wn = face_n[fid as usize];
                    let cn: [f64; 3] = std::array::from_fn(|i| dot3(rot[i], wn));
                    let cosine = dot3(cn, tn);
                    if cosine < NORMAL_GATE_COS {
                        continue;
                    }
                    let entry = grouped.entry((k, fid as usize)).or_insert(([0.0; 3], 0.0));
                    for a in 0..3 {
                        entry.0[a] += tn[a];
                    }
                    entry.1 += 1.0;
                    let ang = cosine.clamp(-1.0, 1.0).acos();
                    nsum += ang * ang;
                    ncount += 1;
                }
                y += stride as usize;
            }
        }
        // Aynı yüzün pikselleri tek örnekte toplanır: `Σ|a − t_i|² = N·|a − t̄|² + sabit`
        // (sabit, maliyet karşılaştırmalarında iptal olur); bu tam ve çok daha hızlıdır.
        let samples: Vec<NormalSample> = grouped
            .into_iter()
            .map(|((view, face), (sum_t, count))| {
                let f = self.faces[face];
                NormalSample {
                    view,
                    face,
                    target: sum_t.map(|v| v / count),
                    count,
                    vars: std::array::from_fn(|c| self.var_of[f[c] as usize]),
                }
            })
            .collect();
        let rms = if count == 0 {
            0.0
        } else {
            (sum / count as f64).sqrt()
        };
        let nrms = self.normal_maps.iter().any(Option::is_some).then(|| {
            if ncount == 0 {
                0.0
            } else {
                (nsum / ncount as f64).sqrt().to_degrees()
            }
        });
        Ok((obs, rms, samples, nrms))
    }

    /// Verilen kontur/örnek kümesi için kırpmalı LM.
    fn solve(&self, h: &mut DVector<f64>, obs: &[Observation], samples: &[NormalSample]) {
        let m = h.len();
        let max_offset = self.cfg.max_offset_m;
        let mut mu = 1e-2;
        let mut cost = self.total_cost(h, obs, samples);
        for _ in 0..self.cfg.max_iters {
            let (_, acc) = self.data_terms(h, obs, samples, true);
            let (data_a, data_g) = acc.expect("jacobian istendi");
            let grad = data_g + &self.reg * &*h;
            let base_a = &self.reg + data_a;
            let mut accepted = false;
            for _ in 0..30 {
                let mut a = base_a.clone();
                for i in 0..m {
                    let d = a[(i, i)];
                    a[(i, i)] = d + mu * d.max(1e-9);
                }
                let Some(chol) = Cholesky::new(a) else {
                    mu *= 10.0;
                    continue;
                };
                let step = chol.solve(&(-&grad));
                let trial =
                    DVector::from_fn(m, |i, _| (h[i] + step[i]).clamp(-max_offset, max_offset));
                let trial_cost = self.total_cost(&trial, obs, samples);
                if trial_cost.is_finite() && trial_cost < cost {
                    let moved = (&trial - &*h).amax();
                    let prev = cost;
                    *h = trial;
                    cost = trial_cost;
                    mu = (mu / 3.0).max(1e-9);
                    accepted = true;
                    if moved < 1e-7 || prev - cost < 1e-10 * prev.max(1e-12) {
                        return;
                    }
                    break;
                }
                mu *= 4.0;
                if mu > 1e12 {
                    break;
                }
            }
            if !accepted {
                return;
            }
        }
    }
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Burun ofsetlerini fit eder.
///
/// `regions.sets["nose"]` boş olmamalı; `views` en az bir görüntü içermeli,
/// her maske (ve varsa normal haritası) `camera.width·camera.height`
/// uzunluğunda, maske sınır içermeli. Köşe sırası ve topoloji korunur; çıktı
/// `vertices` yalnız serbest köşelerde (nose + bant) değişir.
pub fn refine_nose(
    mesh: &TriMesh,
    regions: &Regions,
    views: &[NoseView],
    cfg: &NoseRefineConfig,
) -> Result<NoseRefineResult, RefineError> {
    if views.is_empty() {
        return Err(RefineError::NoViews);
    }
    let finite_nonneg = |x: f64| x.is_finite() && x >= 0.0;
    if !(cfg.max_offset_m.is_finite() && cfg.max_offset_m > 0.0) {
        return Err(RefineError::InvalidConfig("max_offset_m > 0 olmalı"));
    }
    if !(finite_nonneg(cfg.silhouette_weight)
        && finite_nonneg(cfg.normal_weight)
        && finite_nonneg(cfg.smooth_weight)
        && finite_nonneg(cfg.small_weight)
        && finite_nonneg(cfg.outside_weight))
    {
        return Err(RefineError::InvalidConfig(
            "ağırlıklar sonlu ve negatif olmayan olmalı",
        ));
    }
    if cfg.normal_stride == 0 {
        return Err(RefineError::InvalidConfig("normal_stride ≥ 1 olmalı"));
    }
    mesh.validate()?;
    let n = mesh.vertex_count();
    if regions.vertex_count != n {
        return Err(RefineError::RegionMismatch {
            regions: regions.vertex_count,
            mesh: n,
        });
    }

    let use_normals = cfg.normal_weight > 0.0;
    let mut targets = Vec::with_capacity(views.len());
    let mut normal_maps = Vec::with_capacity(views.len());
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
        if let Some(map) = view.normal
            && map.len() != expected
        {
            return Err(RefineError::NormalMapSize {
                view: k,
                expected,
                got: map.len(),
            });
        }
        let field = DistanceField::new(view.silhouette, view.camera.width, view.camera.height)
            .ok_or(RefineError::NoBoundary { view: k })?;
        targets.push(field);
        normal_maps.push(if use_normals { view.normal } else { None });
    }

    // Serbest köşeler: nose ∪ bant.
    if regions.sets.get("nose").is_none_or(Vec::is_empty) {
        return Err(RefineError::NoNose("nose bölgesi yok veya boş"));
    }
    let mut grown = regions.clone();
    grown.grow(mesh, "nose", cfg.band_rings);
    let free: Vec<usize> = grown.sets["nose"].iter().map(|&v| v as usize).collect();
    let m = free.len();
    let mut var_of = vec![usize::MAX; n];
    for (i, &v) in free.iter().enumerate() {
        var_of[v] = i;
    }

    // Cotangent Laplacian satırları (serbest sütunlarla kısıtlı) ve λ_s LfᵀLf.
    let lap = cotangent_laplacian(mesh);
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

    let problem = Problem {
        cams: views.iter().map(|v| v.camera).collect(),
        targets,
        normal_maps,
        base: &mesh.positions,
        faces: &mesh.faces,
        normals: mesh.compute_vertex_normals(),
        free: free.clone(),
        var_of,
        reg,
        lap_rows,
        cfg: cfg.clone(),
        out_scale: 1.0 + cfg.outside_weight,
    };

    let mut work = mesh.clone();
    let mut h = DVector::<f64>::zeros(m);
    let (mut obs, rms_before, mut samples, nrms_before) = problem.select(&mut work, &h)?;
    for _ in 0..cfg.outer_iters {
        if obs.is_empty() && samples.is_empty() {
            break;
        }
        problem.solve(&mut h, &obs, &samples);
        let next = problem.select(&mut work, &h)?;
        obs = next.0;
        samples = next.2;
    }
    let (_, rms_after, _, nrms_after) = problem.select(&mut work, &h)?;

    let mut offsets = vec![0.0; n];
    let mut vertices = mesh.positions.clone();
    for (var, &v) in free.iter().enumerate() {
        offsets[v] = h[var];
        let nv = problem.normals[v];
        for a in 0..3 {
            vertices[v][a] += h[var] * nv[a];
        }
    }
    let mut outside_max = 0.0_f64;
    for v in 0..n {
        if problem.var_of[v] == usize::MAX {
            let d = (0..3)
                .map(|a| (vertices[v][a] - mesh.positions[v][a]).powi(2))
                .sum::<f64>()
                .sqrt();
            outside_max = outside_max.max(d);
        }
    }

    Ok(NoseRefineResult {
        offsets,
        vertices,
        silhouette_rms_before_px: rms_before,
        silhouette_rms_after_px: rms_after,
        normal_rms_before_deg: nrms_before,
        normal_rms_after_deg: nrms_after,
        outside_region_max_displacement_m: outside_max,
    })
}
