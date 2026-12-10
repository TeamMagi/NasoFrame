//! Çok görüntülü ortak kimlik fit'i (SER-8).
//!
//! K görüntü tek bir şekil `β`'yı paylaşır; her görüntünün kendi ifadesi `ψ_k`,
//! kamera dönüşü `R_k` (soldan `R ← exp([δ]×)·R`) ve ötelemesi `t_k` vardır.
//! Köşe `X_v = template_v + shapedirs_v·β + exprdirs_v·ψ_k` (eklem pozları 0),
//! kamera `p = R_k X + t_k` (OpenCV pinhole). Parametre vektörü
//! `[β(S), (δ_k(3), t_k(3), ψ_k(E)) × K]`.
//!
//! Artıklar:
//! 1. landmark: v1'deki gibi, görüntü başına ağırlık/maske ve isteğe bağlı Huber;
//! 2. silüet: kontur köşelerinin silüet maskesinin uzaklık dönüşümündeki değeri
//!    `w_sil·DT(proj(X_v))` (varsayılan işaretsiz DT; `signed_silhouette = true` ise işaretli alt-piksel SDT — gürültüsüz durumda yanlılığı azaltmadığı ölçüldü, seyrek+gürültülü durumda hafif iyi; bkz. [`crate::silhouette`]);
//! 3. yoğun öncül (SER-10, isteğe bağlı, bkz. [`crate::dense`]): piksel başına
//!    UV yazışması `w_uv·sqrt(conf)·(proj(R X_s + t) − piksel)` ve üçgen normali
//!    `w_n·sqrt(conf)·(R n_f(X) − n_tahmin)`;
//! 4. düzenleyiciler: `sqrt(λ_β)·β`, `sqrt(λ_ψ)·ψ_k` ve isteğe bağlı ifade
//!    tutarlılığı `sqrt(λ_c)·(ψ_k − ψ̄)`.
//!
//! Kontur köşeleri her dış yinelemede mevcut tahmine göre yeniden belirlenir ve
//! iç LM adımlarında sabit kalır: ön/arka yüz geçişindeki kenarların köşeleri
//! ile mesh sınır kenarı köşeleri aday olur, CPU render derinlik haritasında
//! görünenler seçilir; ayrıca köşe, mevcut tahminin render silüetinin dış hattına
//! en çok 1 piksel uzakta olmalıdır (iç kıvrımlar elenir).

use std::collections::BTreeMap;

use nalgebra::{DMatrix, DVector, Matrix3, Vector3};
use naso_facemodel::topology::cylindrical_uv_split;
use naso_facemodel::{FaceModel, rodrigues};
use naso_mesh::TriMesh;
use naso_render::{Camera, CpuRenderer, RenderOptions, RenderOutput, Renderer};

use crate::dense::{
    DenseCandidate, DenseConfig, DensePrior, DenseSample, UvAtlas, build_samples, face_normal,
};
use crate::embedding::LandmarkEmbedding;
use crate::error::FitError;
use crate::landmark_fit::{LandmarkFitConfig, fit_landmarks};
use crate::problem::{check_intrinsics, mat3_from_array, mat3_to_array, skew};
use crate::silhouette::DistanceField;

/// Kontur köşesi görünürlüğünde derinlik toleransı, metre.
const CONTOUR_DEPTH_TOLERANCE: f64 = 4e-3;

/// Kontur köşesinin render silüeti dış hattına en çok uzaklığı, piksel.
const CONTOUR_OUTLINE_PX: f64 = 1.0;

/// Kalite ön ayarı.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QualityPreset {
    /// Yalnız landmark; `n_shape ≤ 50`, `n_expr ≤ 10`, 1 dış yineleme.
    Fast,
    /// Landmark + silüet; `n_shape ≤ 100`, `n_expr ≤ 30`, 3 dış yineleme.
    Balanced,
    /// Landmark + silüet + ifade tutarlılığı; `n_shape ≤ 300`, `n_expr ≤ 100`,
    /// 5 dış yineleme, daha sıkı tolerans.
    High,
}

/// Tek görüntünün girdileri.
#[derive(Debug, Clone, Copy)]
pub struct ViewInput<'a> {
    /// İçsel parametreler `(fx, fy, cx, cy)`.
    pub intrinsics: (f64, f64, f64, f64),
    /// Görüntü genişliği.
    pub width: u32,
    /// Görüntü yüksekliği.
    pub height: u32,
    /// Hedef landmark pikselleri (gömme ile aynı sayıda).
    pub landmarks_2d: &'a [[f64; 2]],
    /// Landmark ağırlıkları/görünürlük maskesi (0 = kullanma).
    pub landmark_weights: Option<&'a [f64]>,
    /// İkili silüet maskesi (`width·height`, 0 = dışarısı).
    pub silhouette: Option<&'a [u8]>,
    /// Yoğun öncül (piksel başına UV/normal); `MultiViewConfig::dense` açıksa
    /// kullanılır.
    pub dense: Option<DensePrior<'a>>,
}

/// Çok görüntülü fit yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiViewConfig {
    /// Şekil bileşeni sayısı (modelin sayısına kırpılır).
    pub n_shape: usize,
    /// İfade bileşeni sayısı (modelin sayısına kırpılır).
    pub n_expr: usize,
    /// Şekil düzenleyicisi `λ_β` (piksel²/katsayı²).
    pub shape_reg: f64,
    /// İfade düzenleyicisi `λ_ψ`.
    pub expr_reg: f64,
    /// İfade tutarlılığı `λ_c`; `None` ise yok.
    pub expr_consistency: Option<f64>,
    /// Silüet ağırlığı `w_sil`; 0 ise silüet terimi kapalı.
    pub silhouette_weight: f64,
    /// `true` ise silüet artığı işaretli (alt-piksel) uzaklık dönüşümüyle,
    /// `false` ise eski işaretsiz DT ile hesaplanır.
    pub signed_silhouette: bool,
    /// Landmark Huber eşiği (piksel).
    pub huber_px: Option<f64>,
    /// Dış yineleme sayısı (kontur yeniden belirleme).
    pub outer_iters: usize,
    /// Dış yineleme başına en fazla LM adımı.
    pub max_iters: usize,
    /// Göreli maliyet düşüşü eşiği.
    pub tol: f64,
    /// Yoğun öncül terimleri; `None` ise yok.
    pub dense: Option<DenseConfig>,
}

impl MultiViewConfig {
    /// Ön ayara göre yapılandırma; bileşen sayıları modele kırpılır.
    pub fn preset(p: QualityPreset, model: &FaceModel) -> Self {
        let (shape_cap, expr_cap) = match p {
            QualityPreset::Fast => (50, 10),
            QualityPreset::Balanced => (100, 30),
            QualityPreset::High => (300, 100),
        };
        let n_shape = shape_cap.min(model.shape_count());
        let n_expr = expr_cap.min(model.expr_count());
        match p {
            QualityPreset::Fast => Self {
                n_shape,
                n_expr,
                shape_reg: 1e-2,
                expr_reg: 1e-2,
                expr_consistency: None,
                silhouette_weight: 0.0,
                signed_silhouette: false,
                huber_px: None,
                outer_iters: 1,
                max_iters: 30,
                tol: 1e-8,
                dense: None,
            },
            QualityPreset::Balanced => Self {
                n_shape,
                n_expr,
                shape_reg: 1e-2,
                expr_reg: 1e-2,
                expr_consistency: None,
                silhouette_weight: 1.0,
                signed_silhouette: false,
                huber_px: None,
                outer_iters: 3,
                max_iters: 50,
                tol: 1e-10,
                dense: Some(DenseConfig {
                    uv_weight: 0.5,
                    normal_weight: 0.0,
                    stride: 8,
                    huber_px: Some(3.0),
                    min_confidence: 0.1,
                }),
            },
            QualityPreset::High => Self {
                n_shape,
                n_expr,
                shape_reg: 1e-2,
                expr_reg: 1e-2,
                expr_consistency: Some(1e-2),
                silhouette_weight: 1.0,
                signed_silhouette: false,
                huber_px: None,
                outer_iters: 5,
                max_iters: 100,
                tol: 1e-12,
                dense: Some(DenseConfig {
                    uv_weight: 0.5,
                    normal_weight: 20.0,
                    stride: 4,
                    huber_px: Some(3.0),
                    min_confidence: 0.1,
                }),
            },
        }
    }
}

/// Tek görüntünün fit sonucu.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewResult {
    /// Kamera rotasyonu; satırlar kamera eksenleri.
    pub rotation: [[f64; 3]; 3],
    /// Kamera ötelemesi `t`, metre.
    pub translation: [f64; 3],
    /// İfade katsayıları `ψ_k`.
    pub expression: Vec<f64>,
    /// Etkin landmark'lar üzerinde piksel RMS hatası.
    pub landmark_rms_px: f64,
    /// Kontur köşelerinin sınıra uzaklık RMS'i; silüet kullanılmadıysa `None`.
    pub silhouette_rms_px: Option<f64>,
    /// Yoğun UV örneklerinin piksel RMS hatası; yoğun terim yoksa `None`.
    pub dense_uv_rms_px: Option<f64>,
    /// Yoğun normal örneklerinin açı RMS'i (derece); normal terimi yoksa `None`.
    pub dense_normal_rms_deg: Option<f64>,
}

/// Çok görüntülü fit sonucu.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiViewResult {
    /// Ortak şekil katsayıları `β`.
    pub shape: Vec<f64>,
    /// Görüntü başına sonuçlar (girdi sırasıyla).
    pub views: Vec<ViewResult>,
    /// Toplam LM adımı sayısı.
    pub iterations: usize,
    /// Son dış yinelemenin iç döngüsü yakınsadı mı.
    pub converged: bool,
}

/// Terim bazında artık kareleri (teşhis/raporlama).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct ResidualBreakdown {
    /// Landmark artık kareleri toplamı (piksel²).
    pub landmark_sq: f64,
    /// Landmark satır sayısı.
    pub landmark_rows: usize,
    /// Silüet artık kareleri toplamı (piksel²).
    pub silhouette_sq: f64,
    /// Silüet satır sayısı.
    pub silhouette_rows: usize,
    /// Yoğun UV artık kareleri toplamı (piksel²).
    pub dense_uv_sq: f64,
    /// Yoğun UV satır sayısı.
    pub dense_uv_rows: usize,
    /// Yoğun normal artık kareleri toplamı (birimsiz).
    pub dense_normal_sq: f64,
    /// Yoğun normal satır sayısı.
    pub dense_normal_rows: usize,
    /// Düzenleyici artık kareleri toplamı.
    pub reg_sq: f64,
    /// Düzenleyici satır sayısı.
    pub reg_rows: usize,
}

/// Dilimin kareleri toplamı.
fn sq_sum(values: &[f64]) -> f64 {
    values.iter().map(|value| value * value).sum()
}

/// Bir görüntünün değişken durumu.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewState {
    /// Kamera rotasyonu.
    pub rotation: [[f64; 3]; 3],
    /// Kamera ötelemesi.
    pub translation: [f64; 3],
    /// İfade katsayıları.
    pub expression: Vec<f64>,
}

/// Çok görüntülü fit durumu: ortak `β` ve görüntü durumları.
#[derive(Debug, Clone, PartialEq)]
pub struct MultiViewState {
    /// Ortak şekil katsayıları.
    pub shape: Vec<f64>,
    /// Görüntü durumları.
    pub views: Vec<ViewState>,
}

/// Köşe ağırlıklı nokta (landmark: 3 köşe, kontur köşesi: 1 köşe).
#[derive(Clone, Copy)]
struct PointRef {
    corners: [(usize, f64); 3],
    count: usize,
}

impl PointRef {
    fn vertex(index: usize) -> Self {
        Self {
            corners: [(index, 1.0), (0, 0.0), (0, 0.0)],
            count: 1,
        }
    }

    fn items(&self) -> &[(usize, f64)] {
        &self.corners[..self.count]
    }
}

/// Bir görüntünün yoğun örnekleri ve satır sayısı.
struct DenseView {
    samples: Vec<DenseSample>,
    rows: usize,
}

/// Bir değerlendirmenin çıktısı.
struct Evaluation {
    residuals: Vec<f64>,
    jacobian: Option<DMatrix<f64>>,
    normal: Option<(DMatrix<f64>, DVector<f64>)>,
    cost: f64,
}

/// Bir artık satırının parametre bloklarına göre türevleri.
///
/// Sütun düzeni `[şekil (S), (δ(3), t(3), ψ(E))_k]`; `pose` altı değerdir.
struct RowTerms {
    shape: Vec<f64>,
    pose: [f64; 6],
    expr: Vec<f64>,
}

impl RowTerms {
    fn new(n_shape: usize, n_expr: usize) -> Self {
        Self {
            shape: vec![0.0; n_shape],
            pose: [0.0; 6],
            expr: vec![0.0; n_expr],
        }
    }

    fn clear(&mut self) {
        self.shape.fill(0.0);
        self.pose = [0.0; 6];
        self.expr.fill(0.0);
    }
}

/// Değerlendirme sırasında toplanan çözücü verisi.
enum SolverData {
    /// Yalnızca maliyet/artık; türev yok.
    None,
    /// Yoğun Jacobian.
    Jacobian(DMatrix<f64>),
    /// Normal denklemler `JᵀJ` ve `Jᵀr`.
    ///
    /// Bir görüntünün satırları `[şekil, poz, ifade]` sıkıştırılmış genişliğinde
    /// satır satır tamponlanır; görüntü bitince tek bir matris çarpımıyla
    /// (`AᵀA`, `Aᵀr`) genel sisteme eklenir (`flush`).
    Normal {
        normal: DMatrix<f64>,
        gradient: DVector<f64>,
        buffer: Vec<f64>,
        rhs: Vec<f64>,
        shape_count: usize,
    },
}

impl SolverData {
    /// Tamponlanan satırları, görüntü blok başlangıcı `col0` ile genel normal
    /// denklemlere ekler ve tamponu boşaltır.
    fn flush(&mut self, col0: usize) {
        let SolverData::Normal {
            normal,
            gradient,
            buffer,
            rhs,
            shape_count,
        } = self
        else {
            return;
        };
        if rhs.is_empty() {
            return;
        }
        let rows = rhs.len();
        let width = buffer.len() / rows;
        let a = DMatrix::from_row_slice(rows, width, buffer);
        let r = DVector::from_column_slice(rhs);
        let gram = a.tr_mul(&a);
        let g = a.tr_mul(&r);
        let s = *shape_count;
        let map = |index: usize| if index < s { index } else { col0 + index - s };
        for i in 0..width {
            gradient[map(i)] += g[i];
            for j in 0..width {
                normal[(map(i), map(j))] += gram[(i, j)];
            }
        }
        buffer.clear();
        rhs.clear();
    }
}

/// Değerlendirme modu: hangi türev verisinin toplanacağını seçer.
///
/// Maliyet denemeleri için [`EvalMode::Cost`], çözücü için
/// [`EvalMode::Normal`], dışa açık Jacobian istekleri için
/// [`EvalMode::Jacobian`] kullanılır.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EvalMode {
    /// Yalnızca artıklar ve maliyet.
    Cost,
    /// Artıklar ve yoğun Jacobian.
    Jacobian,
    /// Artıklar, `JᵀJ` ve `Jᵀr`.
    Normal,
}

/// Çok görüntülü problem: tabanlar, hedefler, DT alanları ve topoloji.
pub struct MultiViewProblem<'a> {
    model: &'a FaceModel,
    emb: &'a LandmarkEmbedding,
    views: &'a [ViewInput<'a>],
    cfg: MultiViewConfig,
    weights: Vec<Vec<f64>>,
    fields: Vec<Option<DistanceField>>,
    dense: Vec<Option<DenseView>>,
    interior_edges: Vec<([u32; 2], [usize; 2])>,
    boundary_vertices: Vec<u32>,
}

impl<'a> MultiViewProblem<'a> {
    /// Girdileri doğrulayıp problemi kurar. `cfg.n_shape/n_expr` modeli
    /// aşamaz (aşarsa hata; [`fit_multiview`] önce kırpar).
    pub fn new(
        model: &'a FaceModel,
        emb: &'a LandmarkEmbedding,
        views: &'a [ViewInput<'a>],
        cfg: &MultiViewConfig,
    ) -> Result<Self, FitError> {
        if views.is_empty() {
            return Err(FitError::InvalidConfig {
                reason: "en az bir görüntü gerekli".to_owned(),
            });
        }
        if cfg.n_shape > model.shape_count() || cfg.n_expr > model.expr_count() {
            return Err(FitError::InvalidConfig {
                reason: format!(
                    "istenen bileşen sayısı modeli aşıyor: n_shape={}/{} n_expr={}/{}",
                    cfg.n_shape,
                    model.shape_count(),
                    cfg.n_expr,
                    model.expr_count()
                ),
            });
        }
        let nonneg = |value: f64| value.is_finite() && value >= 0.0;
        if !nonneg(cfg.shape_reg)
            || !nonneg(cfg.expr_reg)
            || !nonneg(cfg.silhouette_weight)
            || !cfg.expr_consistency.is_none_or(nonneg)
            || !cfg.tol.is_finite()
        {
            return Err(FitError::InvalidConfig {
                reason: "düzenleyiciler/ağırlıklar negatif veya sonlu değil".to_owned(),
            });
        }
        if let Some(delta) = cfg.huber_px
            && (!delta.is_finite() || delta <= 0.0)
        {
            return Err(FitError::InvalidConfig {
                reason: format!("huber_px pozitif olmalı ({delta})"),
            });
        }
        if cfg.outer_iters == 0 || cfg.max_iters == 0 {
            return Err(FitError::InvalidConfig {
                reason: "outer_iters ve max_iters en az 1 olmalı".to_owned(),
            });
        }
        if emb.faces.len() != emb.corners.len() || emb.faces.len() != emb.bary.len() {
            return Err(FitError::Incompatible {
                reason: "gömme alanlarının uzunlukları eşit değil".to_owned(),
            });
        }
        let vertex_count = model.vertex_count();
        for (landmark, (corners, bary)) in emb.corners.iter().zip(&emb.bary).enumerate() {
            if !bary.iter().all(|value| value.is_finite()) {
                return Err(FitError::NonFinite {
                    name: "barycentric koordinat",
                });
            }
            if corners.iter().any(|&index| index as usize >= vertex_count) {
                return Err(FitError::Incompatible {
                    reason: format!("landmark {landmark} köşe indeksi model dışında"),
                });
            }
        }

        if let Some(dense) = &cfg.dense {
            dense.validate()?;
        }
        for view in views {
            if let Some(prior) = &view.dense {
                prior.validate(view.width, view.height)?;
            }
        }
        let atlas = match &cfg.dense {
            Some(dense)
                if (dense.uv_weight > 0.0 || dense.normal_weight > 0.0)
                    && views.iter().any(|view| view.dense.is_some()) =>
            {
                let split = cylindrical_uv_split(&model.template_mesh());
                Some(UvAtlas::new(&split)?)
            }
            _ => None,
        };
        let dense: Vec<Option<DenseView>> = views
            .iter()
            .map(|view| match (&cfg.dense, &view.dense, &atlas) {
                (Some(dense_cfg), Some(prior), Some(atlas)) => {
                    let samples = build_samples(prior, dense_cfg, atlas);
                    let rows = samples
                        .iter()
                        .map(|sample| {
                            usize::from(dense_cfg.uv_weight > 0.0) * 2
                                + if sample.normal.is_some() { 3 } else { 0 }
                        })
                        .sum();
                    Some(DenseView { samples, rows })
                }
                _ => None,
            })
            .collect();

        let mut weights = Vec::with_capacity(views.len());
        let mut fields = Vec::with_capacity(views.len());
        for view in views {
            check_intrinsics(view.intrinsics)?;
            if view.width == 0 || view.height == 0 {
                return Err(FitError::InvalidConfig {
                    reason: "görüntü boyutu sıfır".to_owned(),
                });
            }
            if view.landmarks_2d.len() != emb.len() {
                return Err(FitError::LengthMismatch {
                    name: "hedef landmark",
                    expected: emb.len(),
                    got: view.landmarks_2d.len(),
                });
            }
            if !view.landmarks_2d.iter().flatten().all(|v| v.is_finite()) {
                return Err(FitError::NonFinite {
                    name: "hedef landmark",
                });
            }
            let view_weights = match view.landmark_weights {
                Some(values) => {
                    if values.len() != emb.len() {
                        return Err(FitError::LengthMismatch {
                            name: "ağırlık",
                            expected: emb.len(),
                            got: values.len(),
                        });
                    }
                    if !values.iter().all(|w| nonneg(*w)) {
                        return Err(FitError::NonFinite { name: "ağırlık" });
                    }
                    values.to_vec()
                }
                None => vec![1.0; emb.len()],
            };
            weights.push(view_weights);
            let expected = view.width as usize * view.height as usize;
            if let Some(mask) = view.silhouette
                && mask.len() != expected
            {
                return Err(FitError::LengthMismatch {
                    name: "silüet maskesi",
                    expected,
                    got: mask.len(),
                });
            }
            let field = match view.silhouette {
                Some(mask) if cfg.silhouette_weight > 0.0 => Some(if cfg.signed_silhouette {
                    DistanceField::new_signed(mask, view.width, view.height)
                } else {
                    DistanceField::new(mask, view.width, view.height)
                }),
                _ => None,
            };
            fields.push(field);
        }

        let mut by_edge: BTreeMap<[u32; 2], Vec<usize>> = BTreeMap::new();
        for (face_index, face) in model.faces().iter().enumerate() {
            for (a, b) in [(face[0], face[1]), (face[1], face[2]), (face[2], face[0])] {
                let key = if a < b { [a, b] } else { [b, a] };
                by_edge.entry(key).or_default().push(face_index);
            }
        }
        let mut interior_edges = Vec::new();
        let mut boundary_vertices = Vec::new();
        for (edge, faces) in by_edge {
            match faces.as_slice() {
                [a, b] => interior_edges.push((edge, [*a, *b])),
                [_] => boundary_vertices.extend(edge),
                _ => {}
            }
        }
        boundary_vertices.sort_unstable();
        boundary_vertices.dedup();

        Ok(Self {
            model,
            emb,
            views,
            cfg: cfg.clone(),
            weights,
            fields,
            dense,
            interior_edges,
            boundary_vertices,
        })
    }

    /// Görüntü sayısı `K`.
    pub fn view_count(&self) -> usize {
        self.views.len()
    }

    /// Parametre sayısı: `S + K·(6 + E)`.
    pub fn parameter_count(&self) -> usize {
        self.cfg.n_shape + self.views.len() * (6 + self.cfg.n_expr)
    }

    /// Görüntü `view` için silüet terimi etkin mi.
    pub fn silhouette_active(&self, view: usize) -> bool {
        self.fields[view].is_some()
    }

    /// Görüntü `view` için yoğun örnek sayısı (terim kapalıysa 0).
    pub fn dense_sample_count(&self, view: usize) -> usize {
        self.dense[view]
            .as_ref()
            .map_or(0, |dense| dense.samples.len())
    }

    /// Görüntü `view` için yoğun satır bölünmesi: `(UV satırı, normal satırı)`.
    ///
    /// UV terimi açıksa örnek başına 2, normali olan örnek başına 3 satır.
    pub fn dense_row_split(&self, view: usize) -> (usize, usize) {
        self.dense[view].as_ref().map_or((0, 0), |dense| {
            let uv_on = self
                .cfg
                .dense
                .as_ref()
                .is_some_and(|config| config.uv_weight > 0.0);
            let normal = dense
                .samples
                .iter()
                .filter(|sample| sample.normal.is_some())
                .count();
            (if uv_on { 2 * dense.samples.len() } else { 0 }, 3 * normal)
        })
    }

    /// Köşe konumu `template + shapedirs·β + exprdirs·ψ` (eksik katsayılar 0).
    fn vertex_position(&self, vertex: usize, beta: &[f64], psi: &[f64]) -> [f64; 3] {
        let mut out = self.model.template()[vertex];
        let s_count = self.model.shape_count();
        let e_count = self.model.expr_count();
        let shapedirs = self.model.shapedirs();
        let exprdirs = self.model.exprdirs();
        for (axis, value) in out.iter_mut().enumerate() {
            let shape_row = (vertex * 3 + axis) * s_count;
            for (component, &coefficient) in beta.iter().take(self.cfg.n_shape).enumerate() {
                *value += shapedirs[shape_row + component] * coefficient;
            }
            let expr_row = (vertex * 3 + axis) * e_count;
            for (component, &coefficient) in psi.iter().take(self.cfg.n_expr).enumerate() {
                *value += exprdirs[expr_row + component] * coefficient;
            }
        }
        out
    }

    fn point_position(&self, point: &PointRef, beta: &[f64], psi: &[f64]) -> Vector3<f64> {
        let mut sum = Vector3::zeros();
        for &(vertex, weight) in point.items() {
            sum += weight * Vector3::from(self.vertex_position(vertex, beta, psi));
        }
        sum
    }

    /// Yoğun örnek adayının (üçgen + barycentric) konumu.
    fn candidate_position(
        &self,
        candidate: &DenseCandidate,
        beta: &[f64],
        psi: &[f64],
    ) -> Vector3<f64> {
        let mut sum = Vector3::zeros();
        for (&vertex, &weight) in candidate.corners.iter().zip(&candidate.bary) {
            sum += weight * Vector3::from(self.vertex_position(vertex, beta, psi));
        }
        sum
    }

    /// Bir görüntü için tüm köşe konumları.
    pub fn vertices(&self, state: &MultiViewState, view: usize) -> Vec<[f64; 3]> {
        (0..self.model.vertex_count())
            .map(|vertex| self.vertex_position(vertex, &state.shape, &state.views[view].expression))
            .collect()
    }

    /// Mevcut tahmine göre her görüntü için kontur köşelerini belirler
    /// (silüet kapalı görüntüler için boş liste).
    pub fn select_contours(&self, state: &MultiViewState) -> Result<Vec<Vec<u32>>, FitError> {
        let mut contours = Vec::with_capacity(self.views.len());
        for (k, view) in self.views.iter().enumerate() {
            if self.fields[k].is_none() {
                contours.push(Vec::new());
                continue;
            }
            let vs = &state.views[k];
            let vertices = self.vertices(state, k);
            let rotation = mat3_from_array(&vs.rotation);
            let translation = Vector3::from_row_slice(&vs.translation);
            let center = -(rotation.transpose() * translation);

            let front: Vec<bool> = self
                .model
                .faces()
                .iter()
                .map(|face| {
                    let [a, b, c] = face.map(|index| Vector3::from(vertices[index as usize]));
                    let normal = (b - a).cross(&(c - a));
                    let face_center = (a + b + c) / 3.0;
                    normal.dot(&(center - face_center)) > 0.0
                })
                .collect();
            let mut candidates: Vec<u32> = self.boundary_vertices.clone();
            for (edge, faces) in &self.interior_edges {
                if front[faces[0]] != front[faces[1]] {
                    candidates.extend(edge);
                }
            }
            candidates.sort_unstable();
            candidates.dedup();

            let camera = Camera {
                fx: view.intrinsics.0,
                fy: view.intrinsics.1,
                cx: view.intrinsics.2,
                cy: view.intrinsics.3,
                width: view.width,
                height: view.height,
                rotation: vs.rotation,
                translation: vs.translation,
            };
            let mesh =
                TriMesh::new(vertices.clone(), self.model.faces().to_vec()).map_err(|error| {
                    FitError::Numerical {
                        reason: format!("kontur için mesh kurulamadı: {error}"),
                    }
                })?;
            let render = CpuRenderer
                .render(
                    &mesh,
                    &camera,
                    &RenderOptions {
                        want_normals: false,
                        want_uv: false,
                        ..RenderOptions::default()
                    },
                )
                .map_err(|error| FitError::Numerical {
                    reason: format!("kontur render'ı başarısız: {error}"),
                })?;
            // Pürüzlü/dışbükey olmayan meshlerde ön/arka geçişi iç kıvrımlarda da
            // oluşur; yalnız render silüetinin dış hattında olanlar kontur sayılır.
            let outline = DistanceField::new(&render.silhouette, view.width, view.height);
            contours.push(
                candidates
                    .into_iter()
                    .filter(|&vertex| {
                        let position = vertices[vertex as usize];
                        is_visible(&render, &camera, position, CONTOUR_DEPTH_TOLERANCE)
                            && camera.project(position).is_some_and(|(pixel, _)| {
                                outline
                                    .sample(pixel[0], pixel[1])
                                    .is_some_and(|(distance, _)| distance <= CONTOUR_OUTLINE_PX)
                            })
                    })
                    .collect(),
            );
        }
        Ok(contours)
    }

    /// Her görüntü için yoğun örneklerin hangi UV adayının görünen yüzey
    /// olduğunu seçer (örnek sırasıyla aday indeksleri).
    ///
    /// Silindirik UV bire bir olmadığından aynı UV birden çok üçgene düşer.
    /// Seçim mevcut tahminle yapılır: yeniden izdüşüm hatası en küçük aday;
    /// hata 0,5 piksel içinde eşitse kameraya daha yakın (görünen) aday.
    /// Yoğun terim kapalı görüntüler için boş liste döner.
    pub fn select_dense(&self, state: &MultiViewState) -> Result<Vec<Vec<u32>>, FitError> {
        let mut choices = Vec::with_capacity(self.views.len());
        for (k, view) in self.views.iter().enumerate() {
            let Some(dense) = &self.dense[k] else {
                choices.push(Vec::new());
                continue;
            };
            let vs = &state.views[k];
            let rotation = mat3_from_array(&vs.rotation);
            let translation = Vector3::from_row_slice(&vs.translation);
            let (fx, fy, cx, cy) = view.intrinsics;
            let mut view_choices = Vec::with_capacity(dense.samples.len());
            for sample in &dense.samples {
                if sample.candidates.len() == 1 {
                    view_choices.push(0);
                    continue;
                }
                let mut best: Option<(u32, f64, f64)> = None;
                for (index, candidate) in sample.candidates.iter().enumerate() {
                    let position = self.candidate_position(candidate, &state.shape, &vs.expression);
                    let camera = rotation * position + translation;
                    let z = camera[2];
                    if !z.is_finite() || z <= 1e-9 {
                        continue;
                    }
                    let du = fx * camera[0] / z + cx - sample.target[0];
                    let dv = fy * camera[1] / z + cy - sample.target[1];
                    let error = (du * du + dv * dv).sqrt();
                    let better = match best {
                        None => true,
                        Some((_, best_error, best_depth)) => {
                            error < best_error - 0.5
                                || ((error - best_error).abs() <= 0.5 && z < best_depth)
                        }
                    };
                    if better {
                        best = Some((index as u32, error, z));
                    }
                }
                view_choices.push(best.map_or(0, |(index, _, _)| index));
            }
            choices.push(view_choices);
        }
        Ok(choices)
    }

    /// Durumu `step` (`[δβ, (δ, δt, δψ)×K]`) ile günceller; dönüşler soldan.
    pub fn apply_step(&self, state: &MultiViewState, step: &DVector<f64>) -> MultiViewState {
        let s_count = self.cfg.n_shape;
        let e_count = self.cfg.n_expr;
        let mut next = state.clone();
        for (component, value) in next.shape.iter_mut().enumerate() {
            *value += step[component];
        }
        for (k, view) in next.views.iter_mut().enumerate() {
            let col = s_count + k * (6 + e_count);
            let increment = mat3_from_array(&rodrigues([step[col], step[col + 1], step[col + 2]]));
            view.rotation = mat3_to_array(&(increment * mat3_from_array(&view.rotation)));
            for axis in 0..3 {
                view.translation[axis] += step[col + 3 + axis];
            }
            for (component, value) in view.expression.iter_mut().enumerate() {
                *value += step[col + 6 + component];
            }
        }
        next
    }

    /// Artık vektörü (kontur kümeleri sabit).
    pub fn residuals(
        &self,
        state: &MultiViewState,
        contours: &[Vec<u32>],
    ) -> Result<Vec<f64>, FitError> {
        self.checked_evaluate(state, contours, EvalMode::Cost)
            .map(|evaluation| evaluation.residuals)
    }

    /// Terim bazında artık kareleri toplamı ve satır sayısı (kontur sabit).
    ///
    /// Satır sırası [`Self::residuals`] ile aynıdır; teşhis ve raporlama içindir.
    pub fn residual_breakdown(
        &self,
        state: &MultiViewState,
        contours: &[Vec<u32>],
    ) -> Result<ResidualBreakdown, FitError> {
        let residuals = self.residuals(state, contours)?;
        let mut out = ResidualBreakdown::default();
        let uv_on = self
            .cfg
            .dense
            .as_ref()
            .is_some_and(|config| config.uv_weight > 0.0);
        let mut row = 0;
        for (k, contour) in contours.iter().enumerate() {
            let landmarks = 2 * self.emb.len();
            out.landmark_sq += sq_sum(&residuals[row..row + landmarks]);
            out.landmark_rows += landmarks;
            row += landmarks;

            out.silhouette_sq += sq_sum(&residuals[row..row + contour.len()]);
            out.silhouette_rows += contour.len();
            row += contour.len();

            if let Some(dense) = &self.dense[k] {
                for sample in &dense.samples {
                    if uv_on {
                        out.dense_uv_sq += sq_sum(&residuals[row..row + 2]);
                        out.dense_uv_rows += 2;
                        row += 2;
                    }
                    if sample.normal.is_some() {
                        out.dense_normal_sq += sq_sum(&residuals[row..row + 3]);
                        out.dense_normal_rows += 3;
                        row += 3;
                    }
                }
            }
        }
        let s_count = self.cfg.n_shape;
        let e_count = self.cfg.n_expr;
        let reg_rows = s_count
            + self.views.len() * e_count
            + self
                .cfg
                .expr_consistency
                .filter(|_| self.views.len() > 1)
                .map_or(0, |_| self.views.len() * e_count);
        out.reg_sq = sq_sum(&residuals[row..row + reg_rows]);
        out.reg_rows = reg_rows;
        row += reg_rows;
        debug_assert_eq!(row, residuals.len());
        Ok(out)
    }

    /// Robust maliyet (kontur kümeleri sabit).
    pub fn cost(&self, state: &MultiViewState, contours: &[Vec<u32>]) -> Result<f64, FitError> {
        self.checked_evaluate(state, contours, EvalMode::Cost)
            .map(|evaluation| evaluation.cost)
    }

    /// Analitik artık vektörü ve yoğun Jacobian (kontur kümeleri sabit).
    ///
    /// Sütunlar `[β(S), (δ_k(3), t_k(3), ψ_k(E)) × K]`.
    pub fn residuals_and_jacobian(
        &self,
        state: &MultiViewState,
        contours: &[Vec<u32>],
    ) -> Result<(Vec<f64>, DMatrix<f64>), FitError> {
        let evaluation = self.checked_evaluate(state, contours, EvalMode::Jacobian)?;
        let jacobian = evaluation.jacobian.ok_or_else(|| FitError::Numerical {
            reason: "Jacobian üretilemedi".to_owned(),
        })?;
        Ok((evaluation.residuals, jacobian))
    }

    fn checked_evaluate(
        &self,
        state: &MultiViewState,
        contours: &[Vec<u32>],
        mode: EvalMode,
    ) -> Result<Evaluation, FitError> {
        let dense = self.select_dense(state)?;
        self.checked_evaluate_with(state, contours, &dense, mode)
    }

    fn checked_evaluate_with(
        &self,
        state: &MultiViewState,
        contours: &[Vec<u32>],
        dense: &[Vec<u32>],
        mode: EvalMode,
    ) -> Result<Evaluation, FitError> {
        if state.shape.len() != self.cfg.n_shape
            || state.views.len() != self.views.len()
            || state
                .views
                .iter()
                .any(|view| view.expression.len() != self.cfg.n_expr)
        {
            return Err(FitError::Incompatible {
                reason: "durum boyutları problemle uyuşmuyor".to_owned(),
            });
        }
        if contours.len() != self.views.len() {
            return Err(FitError::LengthMismatch {
                name: "kontur kümesi",
                expected: self.views.len(),
                got: contours.len(),
            });
        }
        if dense.len() != self.views.len() {
            return Err(FitError::LengthMismatch {
                name: "yoğun seçim",
                expected: self.views.len(),
                got: dense.len(),
            });
        }
        self.evaluate(state, contours, dense, mode)
            .ok_or(FitError::PointsBehindCamera)
    }

    /// Bir nokta satırının türev bileşenlerini doldurur. `coefficient`, satırın
    /// kamera uzayına göre `∂r/∂p` katsayısıdır.
    fn fill_point_terms(
        &self,
        terms: &mut RowTerms,
        coefficient: &[f64; 3],
        pose: (&Vector3<f64>, &Matrix3<f64>),
        point: &PointRef,
    ) {
        terms.clear();
        let s_count = self.cfg.n_shape;
        let e_count = self.cfg.n_expr;
        let s_model = self.model.shape_count();
        let e_model = self.model.expr_count();
        let shapedirs = self.model.shapedirs();
        let exprdirs = self.model.exprdirs();
        let (rotated, rotation) = pose;
        let spin = -skew(rotated);
        for j in 0..3 {
            let mut value = 0.0;
            for c in 0..3 {
                value += coefficient[c] * spin[(c, j)];
            }
            terms.pose[j] = value;
            terms.pose[3 + j] = coefficient[j];
        }
        let mut in_world = [0.0; 3];
        for (c, slot) in in_world.iter_mut().enumerate() {
            for (q, &coef) in coefficient.iter().enumerate() {
                *slot += coef * rotation[(q, c)];
            }
        }
        for &(vertex, weight) in point.items() {
            for (axis, &factor) in in_world.iter().enumerate() {
                let scaled = weight * factor;
                let shape_row = (vertex * 3 + axis) * s_model;
                for component in 0..s_count {
                    terms.shape[component] += scaled * shapedirs[shape_row + component];
                }
                let expr_row = (vertex * 3 + axis) * e_model;
                for component in 0..e_count {
                    terms.expr[component] += scaled * exprdirs[expr_row + component];
                }
            }
        }
    }

    /// Bir satırı çözücü verisine yazar (normal denklemlerde tamponlar).
    fn emit_row(
        &self,
        solver: &mut SolverData,
        row: usize,
        col0: usize,
        terms: &RowTerms,
        residual: f64,
    ) {
        match solver {
            SolverData::None => {}
            SolverData::Jacobian(jacobian) => {
                for (index, &value) in terms.shape.iter().enumerate() {
                    jacobian[(row, index)] = value;
                }
                for (index, &value) in terms.pose.iter().enumerate() {
                    jacobian[(row, col0 + index)] = value;
                }
                for (index, &value) in terms.expr.iter().enumerate() {
                    jacobian[(row, col0 + 6 + index)] = value;
                }
            }
            SolverData::Normal { buffer, rhs, .. } => {
                buffer.extend_from_slice(&terms.shape);
                buffer.extend_from_slice(&terms.pose);
                buffer.extend_from_slice(&terms.expr);
                rhs.push(residual);
            }
        }
    }

    /// Görüntü `k` için yoğun UV ve normal artıklarını (ve Jacobian'ını) yazar.
    #[allow(clippy::too_many_arguments)]
    fn evaluate_dense(
        &self,
        k: usize,
        state: &MultiViewState,
        choices: &[u32],
        residuals: &mut [f64],
        solver: &mut SolverData,
        terms: &mut RowTerms,
        row: &mut usize,
        cost: &mut f64,
    ) -> Option<()> {
        let (Some(dense), Some(dense_cfg)) = (&self.dense[k], &self.cfg.dense) else {
            return Some(());
        };
        let view = &self.views[k];
        let vs = &state.views[k];
        let rotation = mat3_from_array(&vs.rotation);
        let translation = Vector3::from_row_slice(&vs.translation);
        let col0 = self.cfg.n_shape + k * (6 + self.cfg.n_expr);
        let (fx, fy, cx, cy) = view.intrinsics;
        let uv_on = dense_cfg.uv_weight > 0.0;
        let s_count = self.cfg.n_shape;
        let e_count = self.cfg.n_expr;
        let s_model = self.model.shape_count();
        let e_model = self.model.expr_count();
        let shapedirs = self.model.shapedirs();
        let exprdirs = self.model.exprdirs();

        for (sample_index, sample) in dense.samples.iter().enumerate() {
            let chosen = choices[sample_index] as usize;
            let candidate = sample
                .candidates
                .get(chosen)
                .or_else(|| sample.candidates.first())?;
            let weighted = dense_cfg.uv_weight * sample.conf_sqrt;
            if uv_on {
                let point = PointRef {
                    corners: [
                        (candidate.corners[0], candidate.bary[0]),
                        (candidate.corners[1], candidate.bary[1]),
                        (candidate.corners[2], candidate.bary[2]),
                    ],
                    count: 3,
                };
                let position = self.point_position(&point, &state.shape, &vs.expression);
                let rotated = rotation * position;
                let camera = rotated + translation;
                let z = camera[2];
                if !z.is_finite() || z <= 1e-9 {
                    return None;
                }
                let error = [
                    fx * camera[0] / z + cx - sample.target[0],
                    fy * camera[1] / z + cy - sample.target[1],
                ];
                let magnitude = (error[0] * error[0] + error[1] * error[1]).sqrt();
                let robust = match dense_cfg.huber_px {
                    Some(delta) if magnitude > delta => (delta / magnitude).sqrt(),
                    _ => 1.0,
                };
                let effective = weighted * robust;
                residuals[*row] = effective * error[0];
                residuals[*row + 1] = effective * error[1];
                *cost += weighted
                    * weighted
                    * match dense_cfg.huber_px {
                        Some(delta) if magnitude > delta => 2.0 * delta * magnitude - delta * delta,
                        _ => magnitude * magnitude,
                    };
                let a = [
                    [
                        effective * fx / z,
                        0.0,
                        -effective * fx * camera[0] / (z * z),
                    ],
                    [
                        0.0,
                        effective * fy / z,
                        -effective * fy * camera[1] / (z * z),
                    ],
                ];
                for (offset, coefficient) in a.iter().enumerate() {
                    self.fill_point_terms(terms, coefficient, (&rotated, &rotation), &point);
                    self.emit_row(solver, *row + offset, col0, terms, residuals[*row + offset]);
                }
                *row += 2;
            }

            let Some(target) = sample.normal else {
                continue;
            };
            let base_weight = dense_cfg.normal_weight * sample.conf_sqrt;
            let positions = candidate.corners.map(|vertex| {
                Vector3::from(self.vertex_position(vertex, &state.shape, &vs.expression))
            });
            let this_row = *row;
            *row += 3;
            let Some((normal, derivatives)) =
                face_normal(&positions[0], &positions[1], &positions[2])
            else {
                // Dejenere üçgen: artık sıfır kalır (bilgi yok).
                continue;
            };
            let camera_normal = rotation * normal;
            let difference = camera_normal - Vector3::from(target);
            let weighted = base_weight;
            // ∂(R n)/∂δ = −[R n]× (soldan R ← exp([δ]×)·R).
            let spin = -skew(&camera_normal);
            for r in 0..3 {
                residuals[this_row + r] = weighted * difference[r];
            }
            *cost += weighted * weighted * difference.norm_squared();
            for r in 0..3 {
                terms.clear();
                for j in 0..3 {
                    terms.pose[j] = weighted * spin[(r, j)];
                }
                for (corner, derivative) in candidate.corners.iter().zip(&derivatives) {
                    let block = weighted * (rotation * derivative);
                    for axis in 0..3 {
                        let factor = block[(r, axis)];
                        let shape_row = (corner * 3 + axis) * s_model;
                        for component in 0..s_count {
                            terms.shape[component] += factor * shapedirs[shape_row + component];
                        }
                        let expr_row = (corner * 3 + axis) * e_model;
                        for component in 0..e_count {
                            terms.expr[component] += factor * exprdirs[expr_row + component];
                        }
                    }
                }
                self.emit_row(solver, this_row + r, col0, terms, residuals[this_row + r]);
            }
        }
        Some(())
    }

    /// Yoğun UV piksel RMS'i ve normal açı RMS'i (derece).
    fn dense_metrics(
        &self,
        state: &MultiViewState,
        k: usize,
        choices: &[u32],
    ) -> (Option<f64>, Option<f64>) {
        let (Some(dense), Some(dense_cfg)) = (&self.dense[k], &self.cfg.dense) else {
            return (None, None);
        };
        let view = &self.views[k];
        let vs = &state.views[k];
        let rotation = mat3_from_array(&vs.rotation);
        let translation = Vector3::from_row_slice(&vs.translation);
        let (fx, fy, cx, cy) = view.intrinsics;
        let (mut uv_sum, mut uv_count) = (0.0, 0_usize);
        let (mut n_sum, mut n_count) = (0.0, 0_usize);
        for (sample_index, sample) in dense.samples.iter().enumerate() {
            let candidate = sample
                .candidates
                .get(choices[sample_index] as usize)
                .or_else(|| sample.candidates.first());
            let Some(candidate) = candidate else {
                continue;
            };
            if dense_cfg.uv_weight > 0.0 {
                let point = PointRef {
                    corners: [
                        (candidate.corners[0], candidate.bary[0]),
                        (candidate.corners[1], candidate.bary[1]),
                        (candidate.corners[2], candidate.bary[2]),
                    ],
                    count: 3,
                };
                let camera = rotation * self.point_position(&point, &state.shape, &vs.expression)
                    + translation;
                if camera[2] > 1e-9 {
                    let du = fx * camera[0] / camera[2] + cx - sample.target[0];
                    let dv = fy * camera[1] / camera[2] + cy - sample.target[1];
                    uv_sum += du * du + dv * dv;
                    uv_count += 1;
                }
            }
            if let Some(target) = sample.normal {
                let positions = candidate.corners.map(|vertex| {
                    Vector3::from(self.vertex_position(vertex, &state.shape, &vs.expression))
                });
                if let Some((normal, _)) = face_normal(&positions[0], &positions[1], &positions[2])
                {
                    let cosine = (rotation * normal)
                        .dot(&Vector3::from(target))
                        .clamp(-1.0, 1.0);
                    let angle = cosine.acos().to_degrees();
                    n_sum += angle * angle;
                    n_count += 1;
                }
            }
        }
        (
            (uv_count > 0).then(|| (uv_sum / uv_count as f64).sqrt()),
            (n_count > 0).then(|| (n_sum / n_count as f64).sqrt()),
        )
    }

    fn evaluate(
        &self,
        state: &MultiViewState,
        contours: &[Vec<u32>],
        dense: &[Vec<u32>],
        mode: EvalMode,
    ) -> Option<Evaluation> {
        let k_count = self.views.len();
        let s_count = self.cfg.n_shape;
        let e_count = self.cfg.n_expr;
        let lmk_count = self.emb.len();
        let consistency = self.cfg.expr_consistency.filter(|_| k_count > 1);
        let silhouette_rows: usize = contours.iter().map(Vec::len).sum();
        let dense_rows: usize = self.dense.iter().flatten().map(|dense| dense.rows).sum();
        let total = 2 * lmk_count * k_count
            + silhouette_rows
            + dense_rows
            + s_count
            + k_count * e_count
            + consistency.map_or(0, |_| k_count * e_count);
        let n_params = self.parameter_count();
        let mut residuals = vec![0.0; total];
        let mut solver = match mode {
            EvalMode::Cost => SolverData::None,
            EvalMode::Jacobian => SolverData::Jacobian(DMatrix::zeros(total, n_params)),
            EvalMode::Normal => SolverData::Normal {
                normal: DMatrix::zeros(n_params, n_params),
                gradient: DVector::zeros(n_params),
                buffer: Vec::new(),
                rhs: Vec::new(),
                shape_count: s_count,
            },
        };
        let mut terms = RowTerms::new(s_count, e_count);
        let mut cost = 0.0;
        let mut row = 0;
        let active = !matches!(mode, EvalMode::Cost);

        for (k, view) in self.views.iter().enumerate() {
            let vs = &state.views[k];
            let rotation = mat3_from_array(&vs.rotation);
            let translation = Vector3::from_row_slice(&vs.translation);
            let col0 = s_count + k * (6 + e_count);
            let (fx, fy, cx, cy) = view.intrinsics;

            for landmark in 0..lmk_count {
                let weight = self.weights[k][landmark];
                if weight == 0.0 {
                    row += 2;
                    continue;
                }
                let point = PointRef {
                    corners: [
                        (
                            self.emb.corners[landmark][0] as usize,
                            self.emb.bary[landmark][0],
                        ),
                        (
                            self.emb.corners[landmark][1] as usize,
                            self.emb.bary[landmark][1],
                        ),
                        (
                            self.emb.corners[landmark][2] as usize,
                            self.emb.bary[landmark][2],
                        ),
                    ],
                    count: 3,
                };
                let position = self.point_position(&point, &state.shape, &vs.expression);
                let rotated = rotation * position;
                let camera = rotated + translation;
                let z = camera[2];
                if !z.is_finite() || z <= 1e-9 {
                    return None;
                }
                let error = [
                    fx * camera[0] / z + cx - view.landmarks_2d[landmark][0],
                    fy * camera[1] / z + cy - view.landmarks_2d[landmark][1],
                ];
                let magnitude = (error[0] * error[0] + error[1] * error[1]).sqrt();
                let robust = match self.cfg.huber_px {
                    Some(delta) if magnitude > delta => (delta / magnitude).sqrt(),
                    _ => 1.0,
                };
                let effective = weight * robust;
                residuals[row] = effective * error[0];
                residuals[row + 1] = effective * error[1];
                cost += weight
                    * weight
                    * match self.cfg.huber_px {
                        Some(delta) if magnitude > delta => 2.0 * delta * magnitude - delta * delta,
                        _ => magnitude * magnitude,
                    };
                if active {
                    let a = [
                        [
                            effective * fx / z,
                            0.0,
                            -effective * fx * camera[0] / (z * z),
                        ],
                        [
                            0.0,
                            effective * fy / z,
                            -effective * fy * camera[1] / (z * z),
                        ],
                    ];
                    for (offset, coefficient) in a.iter().enumerate() {
                        self.fill_point_terms(
                            &mut terms,
                            coefficient,
                            (&rotated, &rotation),
                            &point,
                        );
                        self.emit_row(
                            &mut solver,
                            row + offset,
                            col0,
                            &terms,
                            residuals[row + offset],
                        );
                    }
                }
                row += 2;
            }

            let view_contour = &contours[k];
            for &vertex in view_contour {
                let this_row = row;
                row += 1;
                let Some(field) = &self.fields[k] else {
                    continue;
                };
                let point = PointRef::vertex(vertex as usize);
                let position = self.point_position(&point, &state.shape, &vs.expression);
                let rotated = rotation * position;
                let camera = rotated + translation;
                let z = camera[2];
                if !z.is_finite() || z <= 1e-9 {
                    continue;
                }
                let u = fx * camera[0] / z + cx;
                let v = fy * camera[1] / z + cy;
                let Some((distance, gradient)) = field.sample(u, v) else {
                    continue;
                };
                let w = self.cfg.silhouette_weight;
                residuals[this_row] = w * distance;
                cost += w * w * distance * distance;
                if active {
                    let a = [[
                        w * gradient[0] * fx / z,
                        w * gradient[1] * fy / z,
                        -w * (gradient[0] * fx * camera[0] + gradient[1] * fy * camera[1])
                            / (z * z),
                    ]];
                    self.fill_point_terms(&mut terms, &a[0], (&rotated, &rotation), &point);
                    self.emit_row(&mut solver, this_row, col0, &terms, residuals[this_row]);
                }
            }

            if self.dense[k].is_some() {
                let choices = dense.get(k)?;
                self.evaluate_dense(
                    k,
                    state,
                    choices,
                    &mut residuals,
                    &mut solver,
                    &mut terms,
                    &mut row,
                    &mut cost,
                )?;
            }
            solver.flush(col0);
        }

        let shape_sqrt = self.cfg.shape_reg.sqrt();
        for component in 0..s_count {
            let value = state.shape[component];
            residuals[row] = shape_sqrt * value;
            cost += self.cfg.shape_reg * value * value;
            if active {
                terms.clear();
                terms.shape[component] = shape_sqrt;
                // Poz/ifade sütunları sıfır; ilk görüntü bloğu (şekil sütunlarını
                // ezmemesi için) başlangıç olarak verilir.
                self.emit_row(&mut solver, row, s_count, &terms, residuals[row]);
            }
            row += 1;
        }
        solver.flush(s_count);
        let expr_sqrt = self.cfg.expr_reg.sqrt();
        for (k, view_state) in state.views.iter().enumerate() {
            let col0 = s_count + k * (6 + e_count);
            for component in 0..e_count {
                let value = view_state.expression[component];
                residuals[row] = expr_sqrt * value;
                cost += self.cfg.expr_reg * value * value;
                if active {
                    terms.clear();
                    terms.expr[component] = expr_sqrt;
                    self.emit_row(&mut solver, row, col0, &terms, residuals[row]);
                }
                row += 1;
            }
            solver.flush(col0);
        }
        if let Some(lambda) = consistency {
            let scale = lambda.sqrt();
            for component in 0..e_count {
                let mean = state
                    .views
                    .iter()
                    .map(|view| view.expression[component])
                    .sum::<f64>()
                    / k_count as f64;
                for (k, view_state) in state.views.iter().enumerate() {
                    let deviation = view_state.expression[component] - mean;
                    residuals[row] = scale * deviation;
                    cost += lambda * deviation * deviation;
                    if active {
                        let entries: Vec<(usize, f64)> = (0..k_count)
                            .map(|j| {
                                let indicator = if j == k { 1.0 } else { 0.0 };
                                (
                                    s_count + j * (6 + e_count) + 6 + component,
                                    scale * (indicator - 1.0 / k_count as f64),
                                )
                            })
                            .collect();
                        match &mut solver {
                            SolverData::None => {}
                            SolverData::Jacobian(jacobian) => {
                                for &(col, value) in &entries {
                                    jacobian[(row, col)] = value;
                                }
                            }
                            SolverData::Normal {
                                normal, gradient, ..
                            } => {
                                for &(col, value) in &entries {
                                    gradient[col] += value * residuals[row];
                                    for &(other, other_value) in &entries {
                                        normal[(col, other)] += value * other_value;
                                    }
                                }
                            }
                        }
                    }
                    row += 1;
                }
            }
        }
        debug_assert_eq!(row, total);

        let (jacobian, normal) = match solver {
            SolverData::None => (None, None),
            SolverData::Jacobian(jacobian) => (Some(jacobian), None),
            SolverData::Normal {
                normal, gradient, ..
            } => (None, Some((normal, gradient))),
        };
        Some(Evaluation {
            residuals,
            jacobian,
            normal,
            cost,
        })
    }

    /// Landmark piksel RMS'i (etkin landmark'lar) ve kontur DT RMS'i.
    fn view_metrics(
        &self,
        state: &MultiViewState,
        contours: &[Vec<u32>],
        k: usize,
    ) -> (f64, Option<f64>) {
        let view = &self.views[k];
        let vs = &state.views[k];
        let rotation = mat3_from_array(&vs.rotation);
        let translation = Vector3::from_row_slice(&vs.translation);
        let (fx, fy, cx, cy) = view.intrinsics;
        let project = |position: Vector3<f64>| {
            let camera = rotation * position + translation;
            (camera[2] > 1e-9).then(|| {
                [
                    fx * camera[0] / camera[2] + cx,
                    fy * camera[1] / camera[2] + cy,
                ]
            })
        };

        let mut sum = 0.0;
        let mut count = 0;
        for landmark in 0..self.emb.len() {
            if self.weights[k][landmark] <= 0.0 {
                continue;
            }
            let point = PointRef {
                corners: [
                    (
                        self.emb.corners[landmark][0] as usize,
                        self.emb.bary[landmark][0],
                    ),
                    (
                        self.emb.corners[landmark][1] as usize,
                        self.emb.bary[landmark][1],
                    ),
                    (
                        self.emb.corners[landmark][2] as usize,
                        self.emb.bary[landmark][2],
                    ),
                ],
                count: 3,
            };
            let position = self.point_position(&point, &state.shape, &vs.expression);
            if let Some(pixel) = project(position) {
                let du = pixel[0] - view.landmarks_2d[landmark][0];
                let dv = pixel[1] - view.landmarks_2d[landmark][1];
                sum += du * du + dv * dv;
                count += 1;
            }
        }
        let landmark_rms = if count > 0 {
            (sum / count as f64).sqrt()
        } else {
            0.0
        };

        let silhouette_rms = self.fields[k].as_ref().map(|field| {
            let mut sum = 0.0;
            let mut count = 0;
            for &vertex in &contours[k] {
                let position = self.point_position(
                    &PointRef::vertex(vertex as usize),
                    &state.shape,
                    &vs.expression,
                );
                if let Some(pixel) = project(position)
                    && let Some((distance, _)) = field.sample(pixel[0], pixel[1])
                {
                    sum += distance * distance;
                    count += 1;
                }
            }
            if count > 0 {
                (sum / count as f64).sqrt()
            } else {
                0.0
            }
        });
        (landmark_rms, silhouette_rms)
    }
}

/// Köşe, derinlik haritasında (3×3 komşulukta) kendi yüzeyiyle eşleşiyor mu.
///
/// Silüet kenarında yüzey eğik olduğundan tek piksel yerine komşuluk taranır.
fn is_visible(render: &RenderOutput, camera: &Camera, vertex: [f64; 3], tolerance: f64) -> bool {
    let Some((pixel, depth)) = camera.project(vertex) else {
        return false;
    };
    let x = pixel[0].floor();
    let y = pixel[1].floor();
    for dy in -1..=1_i64 {
        for dx in -1..=1_i64 {
            let px = x as i64 + dx;
            let py = y as i64 + dy;
            if px < 0 || py < 0 || px >= render.width as i64 || py >= render.height as i64 {
                continue;
            }
            let buffer = render.depth[render.index(px as u32, py as u32)] as f64;
            if buffer.is_finite() && (depth - buffer).abs() <= tolerance {
                return true;
            }
        }
    }
    false
}

/// Çok görüntülü ortak kimlik fit'i.
///
/// Her görüntü için önce v1 [`fit_landmarks`] ile `R_k, t_k, ψ_k` ve `β`
/// başlangıcı bulunur (`β` görüntü sonuçlarının ortalaması). Ardından en çok
/// `outer_iters` kez: kontur köşeleri yeniden belirlenir ve kontur sabitken
/// Levenberg–Marquardt (Marquardt ölçekli sönümleme, Cholesky, analitik
/// Jacobian, yoğun normal denklemler) ile tüm parametreler birlikte
/// iyileştirilir. `n_shape/n_expr` modelin sayılarına kırpılır.
pub fn fit_multiview(
    model: &FaceModel,
    emb: &LandmarkEmbedding,
    views: &[ViewInput],
    cfg: &MultiViewConfig,
) -> Result<MultiViewResult, FitError> {
    let mut cfg = cfg.clone();
    cfg.n_shape = cfg.n_shape.min(model.shape_count());
    cfg.n_expr = cfg.n_expr.min(model.expr_count());
    let problem = MultiViewProblem::new(model, emb, views, &cfg)?;
    let n_shape = cfg.n_shape;
    let n_expr = cfg.n_expr;
    let k_count = views.len();

    // Başlangıç: görüntü başına v1 fit; β ortalaması.
    let init_cfg = LandmarkFitConfig {
        n_shape,
        n_expr,
        shape_reg: cfg.shape_reg,
        expr_reg: cfg.expr_reg,
        max_iters: cfg.max_iters.max(50),
        tol: cfg.tol.min(1e-10),
        huber_px: cfg.huber_px,
    };
    let mut shape = vec![0.0; n_shape];
    let mut view_states = Vec::with_capacity(k_count);
    for (k, view) in views.iter().enumerate() {
        let result = fit_landmarks(
            model,
            emb,
            view.intrinsics,
            view.landmarks_2d,
            Some(&problem.weights[k]),
            &init_cfg,
        )?;
        for (slot, value) in shape.iter_mut().zip(&result.params.shape) {
            *slot += value / k_count as f64;
        }
        view_states.push(ViewState {
            rotation: result.rotation,
            translation: result.translation,
            expression: result.params.expression,
        });
    }
    let mut state = MultiViewState {
        shape,
        views: view_states,
    };
    // Süreklilik: düz yüz normali yerel ve doğrusal olmayan bir terimdir;
    // kaba başlangıçtan yanlış havzaya çeker. Önce normalsiz (yalnız
    // landmark + silüet + UV) yakınsatılır, sonra normal terimi açılır.
    if let Some(dense) = cfg.dense.as_ref().filter(|dense| dense.normal_weight > 0.0) {
        let mut warm = cfg.clone();
        warm.dense = Some(DenseConfig {
            normal_weight: 0.0,
            ..dense.clone()
        });
        warm.outer_iters = 2;
        let warm_problem = MultiViewProblem::new(model, emb, views, &warm)?;
        let warm_result = refine_with_problem(&warm_problem, &warm, state)?;
        state = MultiViewState {
            shape: warm_result.shape,
            views: warm_result
                .views
                .into_iter()
                .map(|view| ViewState {
                    rotation: view.rotation,
                    translation: view.translation,
                    expression: view.expression,
                })
                .collect(),
        };
    }
    refine_with_problem(&problem, &cfg, state)
}

/// Verilen başlangıç durumundan (landmark başlangıcı yapmadan) LM ile iyileştirir.
///
/// [`fit_multiview`]'in başlangıç adımını atlar; ör. landmark'sız yalnız yoğun
/// öncül fit'i veya önceki bir sonucu sürdürmek için. `init` boyutları
/// kırpılmış `n_shape/n_expr` ile uyuşmalıdır.
pub fn refine_multiview(
    model: &FaceModel,
    emb: &LandmarkEmbedding,
    views: &[ViewInput],
    cfg: &MultiViewConfig,
    init: MultiViewState,
) -> Result<MultiViewResult, FitError> {
    let mut cfg = cfg.clone();
    cfg.n_shape = cfg.n_shape.min(model.shape_count());
    cfg.n_expr = cfg.n_expr.min(model.expr_count());
    let problem = MultiViewProblem::new(model, emb, views, &cfg)?;
    if init.shape.len() != cfg.n_shape
        || init.views.len() != views.len()
        || init
            .views
            .iter()
            .any(|view| view.expression.len() != cfg.n_expr)
    {
        return Err(FitError::Incompatible {
            reason: "başlangıç durumu boyutları problemle uyuşmuyor".to_owned(),
        });
    }
    refine_with_problem(&problem, &cfg, init)
}

fn refine_with_problem(
    problem: &MultiViewProblem,
    cfg: &MultiViewConfig,
    mut state: MultiViewState,
) -> Result<MultiViewResult, FitError> {
    let parameter_count = problem.parameter_count();
    let mut iterations = 0;
    let mut converged = false;
    let mut previous_contours: Option<Vec<Vec<u32>>> = None;
    let mut previous_dense: Option<Vec<Vec<u32>>> = None;
    let mut contours = problem.select_contours(&state)?;
    let mut dense = problem.select_dense(&state)?;

    for outer in 0..cfg.outer_iters {
        if outer > 0 {
            contours = problem.select_contours(&state)?;
            dense = problem.select_dense(&state)?;
            if previous_contours.as_ref() == Some(&contours)
                && previous_dense.as_ref() == Some(&dense)
                && converged
            {
                break;
            }
        }
        previous_contours = Some(contours.clone());
        previous_dense = Some(dense.clone());

        let mut cost = problem
            .checked_evaluate_with(&state, &contours, &dense, EvalMode::Cost)?
            .cost;
        let mut mu = 1e-3;
        let mut cached: Option<(DMatrix<f64>, DVector<f64>)> = None;
        converged = false;
        for _ in 0..cfg.max_iters {
            iterations += 1;
            // Durum değişmediyse (reddedilen adım) normal denklemler yeniden
            // kurulmaz; yalnız sönümleme `mu` değişir.
            if cached.is_none() {
                let evaluation =
                    problem.checked_evaluate_with(&state, &contours, &dense, EvalMode::Normal)?;
                cached = evaluation.normal;
            }
            let Some((normal, gradient)) = cached.as_ref() else {
                break;
            };
            let gradient = gradient.clone();
            let mut damped = normal.clone();
            for index in 0..parameter_count {
                let diagonal = damped[(index, index)];
                damped[(index, index)] = diagonal + mu * (diagonal + 1e-12);
            }
            let Some(cholesky) = damped.cholesky() else {
                mu *= 10.0;
                if mu > 1e18 {
                    break;
                }
                continue;
            };
            let step: DVector<f64> = cholesky.solve(&(-&gradient));
            if !step.iter().all(|value| value.is_finite()) {
                mu *= 10.0;
                if mu > 1e18 {
                    break;
                }
                continue;
            }
            let candidate = problem.apply_step(&state, &step);
            let candidate_cost = problem
                .checked_evaluate_with(&candidate, &contours, &dense, EvalMode::Cost)
                .map_or(f64::INFINITY, |evaluation| evaluation.cost);
            if candidate_cost.is_finite() && candidate_cost <= cost {
                let relative = if cost > 0.0 {
                    (cost - candidate_cost) / cost
                } else {
                    0.0
                };
                state = candidate;
                cached = None;
                cost = candidate_cost;
                if relative < cfg.tol || step.norm() < 1e-14 {
                    converged = true;
                    break;
                }
                mu = (mu * 0.3).max(1e-12);
            } else {
                mu *= 10.0;
                if mu > 1e18 {
                    break;
                }
            }
        }
    }

    let final_contours = problem.select_contours(&state)?;
    let final_dense = problem.select_dense(&state)?;
    let views_out = state
        .views
        .iter()
        .enumerate()
        .map(|(k, view)| {
            let (landmark_rms_px, silhouette_rms_px) =
                problem.view_metrics(&state, &final_contours, k);
            let (dense_uv_rms_px, dense_normal_rms_deg) =
                problem.dense_metrics(&state, k, &final_dense[k]);
            ViewResult {
                rotation: view.rotation,
                translation: view.translation,
                expression: view.expression.clone(),
                landmark_rms_px,
                silhouette_rms_px,
                dense_uv_rms_px,
                dense_normal_rms_deg,
            }
        })
        .collect();

    Ok(MultiViewResult {
        shape: state.shape,
        views: views_out,
        iterations,
        converged,
    })
}
