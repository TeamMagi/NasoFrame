//! Non-rigid ICP (Amberg, Romdhani, Vetter 2007) ve Umeyama/Horn rigid hizalama.

use std::time::Instant;

use thiserror::Error;

use super::bvh::{ClosestHit, ClosestPointIndex};
use super::solver::CgReport;
use crate::Vec3;
use crate::error::MeshError;
use crate::mesh::{EPS, TriMesh, dot, norm};

/// Kayıt hataları.
#[derive(Debug, Error, PartialEq)]
pub enum RegistrationError {
    /// Şablon veya hedef mesh geçersiz.
    #[error("mesh geçersiz: {0}")]
    Mesh(#[from] MeshError),

    /// Şablonda köşe/yüz yok.
    #[error("şablon mesh boş")]
    EmptyTemplate,

    /// Hedefte köşe/yüz yok.
    #[error("hedef mesh boş")]
    EmptyTarget,

    /// Sertlik listesi boş.
    #[error("sertlik listesi boş")]
    EmptyStiffness,

    /// Landmark şablon köşe indeksi aralık dışı.
    #[error("landmark köşe indeksi {index} aralık dışında (köşe sayısı: {vertex_count})")]
    LandmarkOutOfRange {
        /// Hatalı indeks.
        index: u32,
        /// Şablon köşe sayısı.
        vertex_count: usize,
    },

    /// Yapılandırma değeri geçersiz.
    #[error("geçersiz yapılandırma: {0}")]
    InvalidConfig(&'static str),
}

/// NICP yapılandırması.
///
/// Sertlik (`stiffness`) değerleri birimsizdir: kayıt içinde şablon, ağırlık
/// merkezi orijine ve RMS yarıçapı 1'e gelecek şekilde normalleştirilir; böylece
/// sertlik ve landmark ağırlığı mesh'in metre cinsinden boyutundan bağımsızdır.
/// `max_distance` ise metredir.
#[derive(Debug, Clone)]
pub struct NicpConfig {
    /// Azalan sertlik (α) listesi; büyük = katı, küçük = serbest.
    pub stiffness: Vec<f64>,
    /// Her sertlik değeri için eşleştir-çöz yineleme sayısı.
    pub iters_per_stiffness: usize,
    /// Afin dönüşümün öteleme bileşeninin sertlikte ağırlığı (Amberg G = diag(1,1,1,γ)).
    pub gamma: f64,
    /// Landmark terimi ağırlığı (β).
    pub landmark_weight: f64,
    /// Bu uzaklıktan (metre) uzak eşleşmeler reddedilir.
    pub max_distance: Option<f64>,
    /// Köşe normali ile hedef yüz normali arası bu açıdan (derece) büyükse reddedilir.
    pub normal_angle_deg: Option<f64>,
    /// Hedefin sınır kenarına/köşesine düşen eşleşmeler reddedilir.
    pub reject_boundary: bool,
    /// CG göreli artık toleransı.
    pub cg_tol: f64,
    /// CG en fazla yineleme sayısı.
    pub cg_max_iter: usize,
}

impl Default for NicpConfig {
    fn default() -> Self {
        Self {
            stiffness: vec![50.0, 20.0, 5.0, 2.0, 0.8, 0.3],
            iters_per_stiffness: 5,
            gamma: 1.0,
            landmark_weight: 5.0,
            max_distance: None,
            normal_angle_deg: Some(60.0),
            reject_boundary: true,
            cg_tol: 1e-10,
            cg_max_iter: 2000,
        }
    }
}

/// Şablon köşesi ile hedef nokta arasındaki landmark eşlemesi.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NicpLandmark {
    /// Şablon köşe indeksi.
    pub template_vertex: u32,
    /// Hedef konumu (metre).
    pub target: Vec3,
}

/// NICP sonucu ve kayıt hatası raporu.
#[derive(Debug, Clone)]
pub struct NicpResult {
    /// Kayıtlı köşeler; şablon köşe sırasıyla (sıra korunur).
    pub vertices: Vec<Vec3>,
    /// Kabul edilen (inlier) köşelerin hedef yüzeye RMS uzaklığı (metre);
    /// hiç inlier yoksa sonsuz.
    pub residual_rms: f64,
    /// Son durumda kabul edilen köşelerin oranı (0..=1).
    pub inlier_ratio: f64,
    /// Her şablon köşesinin hedef yüzeye uzaklığı (metre), reddedilenler dahil.
    pub per_vertex_distance: Vec<f64>,
}

/// NICP aşama süreleri ve çözücü sayaçları (ölçüm/profilleme için).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NicpStats {
    /// En yakın nokta araması + reddetme süresi (saniye).
    pub correspondence_secs: f64,
    /// Sistem kurma (matris/sağ taraf) süresi (saniye).
    pub assembly_secs: f64,
    /// CG çözüm süresi (saniye).
    pub solve_secs: f64,
    /// Toplam eşleştir-çöz yineleme sayısı.
    pub outer_iterations: usize,
    /// Tüm CG çözümlerindeki toplam yineleme sayısı.
    pub cg_iterations: usize,
    /// CG çözümü sayısı (yineleme × 3 bileşen).
    pub cg_solves: usize,
}

type Mat3 = [[f64; 3]; 3];

/// Jacobi öz-ayrışımı (simetrik 4×4); `(özdeğerler, özvektörler)`, özvektör j = `v[.][j]`.
fn jacobi_eigen4(mut a: [[f64; 4]; 4]) -> ([f64; 4], [[f64; 4]; 4]) {
    let mut v = [[0.0; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..100 {
        let mut off = 0.0;
        let mut total = 0.0;
        for (i, row) in a.iter().enumerate() {
            for (j, &x) in row.iter().enumerate() {
                total += x * x;
                if i != j {
                    off += x * x;
                }
            }
        }
        if off <= 1e-30 * total.max(1e-300) {
            break;
        }
        for p in 0..3 {
            for q in p + 1..4 {
                if a[p][q].abs() < 1e-300 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let sign = if theta >= 0.0 { 1.0 } else { -1.0 };
                let t = sign / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in a.iter_mut() {
                    let (x, y) = (row[p], row[q]);
                    row[p] = c * x - s * y;
                    row[q] = s * x + c * y;
                }
                for k in 0..4 {
                    let (x, y) = (a[p][k], a[q][k]);
                    a[p][k] = c * x - s * y;
                    a[q][k] = s * x + c * y;
                }
                for row in v.iter_mut() {
                    let (x, y) = (row[p], row[q]);
                    row[p] = c * x - s * y;
                    row[q] = s * x + c * y;
                }
            }
        }
    }
    ([a[0][0], a[1][1], a[2][2], a[3][3]], v)
}

fn apply_rigid(r: &Mat3, t: Vec3, s: f64, p: Vec3) -> Vec3 {
    let mut o = [0.0; 3];
    for i in 0..3 {
        o[i] = s * (r[i][0] * p[0] + r[i][1] * p[1] + r[i][2] * p[2]) + t[i];
    }
    o
}

/// Benzerlik dönüşümü `target ≈ s·R·source + t` (Umeyama 1991; dönüş Horn'un
/// quaternion yöntemiyle, simetrik 4×4 matrisin Jacobi öz-ayrışımından bulunur).
///
/// `R` satır-öncelikli 3×3, `det R = +1` (yansıma asla üretilmez). `with_scale`
/// yanlışsa `s = 1`. Boş veya farklı uzunlukta girdide birim dönüşüm döner.
pub fn rigid_align(source: &[Vec3], target: &[Vec3], with_scale: bool) -> (Mat3, Vec3, f64) {
    let identity = (
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        [0.0; 3],
        1.0,
    );
    let n = source.len();
    if n == 0 || n != target.len() {
        return identity;
    }
    let inv_n = 1.0 / n as f64;
    let mut ms = [0.0; 3];
    let mut mt = [0.0; 3];
    for (s, t) in source.iter().zip(target) {
        for a in 0..3 {
            ms[a] += s[a] * inv_n;
            mt[a] += t[a] * inv_n;
        }
    }
    let mut sm = [[0.0; 3]; 3]; // sm[a][b] = Σ src_a · tgt_b
    let mut var_s = 0.0;
    for (s, t) in source.iter().zip(target) {
        let sc = [s[0] - ms[0], s[1] - ms[1], s[2] - ms[2]];
        let tc = [t[0] - mt[0], t[1] - mt[1], t[2] - mt[2]];
        var_s += dot(sc, sc);
        for a in 0..3 {
            for b in 0..3 {
                sm[a][b] += sc[a] * tc[b];
            }
        }
    }
    let (sxx, sxy, sxz) = (sm[0][0], sm[0][1], sm[0][2]);
    let (syx, syy, syz) = (sm[1][0], sm[1][1], sm[1][2]);
    let (szx, szy, szz) = (sm[2][0], sm[2][1], sm[2][2]);
    let nmat = [
        [sxx + syy + szz, syz - szy, szx - sxz, sxy - syx],
        [syz - szy, sxx - syy - szz, sxy + syx, szx + sxz],
        [szx - sxz, sxy + syx, -sxx + syy - szz, syz + szy],
        [sxy - syx, szx + sxz, syz + szy, -sxx - syy + szz],
    ];
    let (vals, vecs) = jacobi_eigen4(nmat);
    let mut best = 0;
    for j in 1..4 {
        if vals[j] > vals[best] {
            best = j;
        }
    }
    let (mut w, mut x, mut y, mut z) = (vecs[0][best], vecs[1][best], vecs[2][best], vecs[3][best]);
    let qn = (w * w + x * x + y * y + z * z).sqrt();
    if qn < EPS {
        return identity;
    }
    w /= qn;
    x /= qn;
    y /= qn;
    z /= qn;
    let r: Mat3 = [
        [
            1.0 - 2.0 * (y * y + z * z),
            2.0 * (x * y - w * z),
            2.0 * (x * z + w * y),
        ],
        [
            2.0 * (x * y + w * z),
            1.0 - 2.0 * (x * x + z * z),
            2.0 * (y * z - w * x),
        ],
        [
            2.0 * (x * z - w * y),
            2.0 * (y * z + w * x),
            1.0 - 2.0 * (x * x + y * y),
        ],
    ];
    let mut s = 1.0;
    if with_scale && var_s > EPS {
        let mut num = 0.0;
        for (sp, tp) in source.iter().zip(target) {
            let sc = [sp[0] - ms[0], sp[1] - ms[1], sp[2] - ms[2]];
            let tc = [tp[0] - mt[0], tp[1] - mt[1], tp[2] - mt[2]];
            let rs = apply_rigid(&r, [0.0; 3], 1.0, sc);
            num += dot(tc, rs);
        }
        s = num / var_s;
    }
    let rms = apply_rigid(&r, [0.0; 3], s, ms);
    let t = [mt[0] - rms[0], mt[1] - rms[1], mt[2] - rms[2]];
    (r, t, s)
}

/// Köşe komşuluk grafı (CSR); sertlik Laplacian'ını matris kurmadan uygulamak için.
struct Graph {
    ptr: Vec<usize>,
    adj: Vec<u32>,
}

impl Graph {
    fn new(n: usize, edges: &[[u32; 2]]) -> Self {
        let mut ptr = vec![0_usize; n + 1];
        for e in edges {
            ptr[e[0] as usize + 1] += 1;
            ptr[e[1] as usize + 1] += 1;
        }
        for i in 0..n {
            ptr[i + 1] += ptr[i];
        }
        let mut fill = ptr.clone();
        let mut adj = vec![0_u32; ptr[n]];
        for e in edges {
            adj[fill[e[0] as usize]] = e[1];
            fill[e[0] as usize] += 1;
            adj[fill[e[1] as usize]] = e[0];
            fill[e[1] as usize] += 1;
        }
        Self { ptr, adj }
    }

    fn degree(&self, i: usize) -> usize {
        self.ptr[i + 1] - self.ptr[i]
    }
}

type Block = [f64; 16];

/// Simetrik pozitif tanımlı 4×4 bloğun tersi (Cholesky); olmazsa köşegen tersi.
fn invert_block(a: &Block) -> Block {
    let mut l = [0.0_f64; 16];
    let mut ok = true;
    'chol: for i in 0..4 {
        for j in 0..=i {
            let mut sum = a[4 * i + j];
            for k in 0..j {
                sum -= l[4 * i + k] * l[4 * j + k];
            }
            if i == j {
                if sum <= 1e-300 || !sum.is_finite() {
                    ok = false;
                    break 'chol;
                }
                l[4 * i + i] = sum.sqrt();
            } else {
                l[4 * i + j] = sum / l[4 * j + j];
            }
        }
    }
    let mut inv = [0.0_f64; 16];
    if !ok {
        for i in 0..4 {
            let d = a[5 * i];
            inv[5 * i] = if d.abs() > 1e-300 { 1.0 / d } else { 1.0 };
        }
        return inv;
    }
    for c in 0..4 {
        // L y = e_c, Lᵀ x = y
        let mut y = [0.0_f64; 4];
        for i in 0..4 {
            let mut sum = if i == c { 1.0 } else { 0.0 };
            for k in 0..i {
                sum -= l[4 * i + k] * y[k];
            }
            y[i] = sum / l[4 * i + i];
        }
        for i in (0..4).rev() {
            let mut sum = y[i];
            for k in i + 1..4 {
                sum -= l[4 * k + i] * inv[4 * k + c];
            }
            inv[4 * i + c] = sum / l[4 * i + i];
        }
    }
    inv
}

fn mul_block(b: &Block, x: &[f64]) -> [f64; 4] {
    let mut o = [0.0; 4];
    for (r, out) in o.iter_mut().enumerate() {
        *out = b[4 * r] * x[0] + b[4 * r + 1] * x[1] + b[4 * r + 2] * x[2] + b[4 * r + 3] * x[3];
    }
    o
}

/// Normal denklem sistemi `(S + B) x = rhs`; `S = diag(s) ⊗ L` (kenar-düğüm
/// Laplacian'ı, `s_k = α² g_k²`), `B` köşe başına 4×4 blok köşegen (veri ve landmark
/// terimleri). Üç koordinat bileşeni aynı matrisi paylaşır.
struct BlockSystem<'a> {
    graph: &'a Graph,
    s: [f64; 4],
    blocks: &'a [Block],
    inv_blocks: &'a [Block],
}

impl BlockSystem<'_> {
    fn apply(&self, x: &[f64], y: &mut [f64]) {
        let g = self.graph;
        for i in 0..self.blocks.len() {
            let xi = &x[4 * i..4 * i + 4];
            let mut sum = [0.0_f64; 4];
            for &j in &g.adj[g.ptr[i]..g.ptr[i + 1]] {
                let xj = &x[4 * j as usize..4 * j as usize + 4];
                for k in 0..4 {
                    sum[k] += xj[k];
                }
            }
            let deg = g.degree(i) as f64;
            let bx = mul_block(&self.blocks[i], xi);
            for k in 0..4 {
                y[4 * i + k] = self.s[k] * (deg * xi[k] - sum[k]) + bx[k];
            }
        }
    }

    /// Blok-Jacobi önkoşullu CG; `x` ısıl başlangıçtır.
    fn solve(&self, rhs: &[f64], x: &mut [f64], tol: f64, max_iter: usize) -> CgReport {
        let n4 = rhs.len();
        let dotp = |a: &[f64], b: &[f64]| -> f64 { a.iter().zip(b).map(|(p, q)| p * q).sum() };
        let precond = |r: &[f64], z: &mut [f64]| {
            for (i, inv) in self.inv_blocks.iter().enumerate() {
                let zi = mul_block(inv, &r[4 * i..4 * i + 4]);
                z[4 * i..4 * i + 4].copy_from_slice(&zi);
            }
        };
        let bnorm = dotp(rhs, rhs).sqrt();
        let scale = if bnorm > 0.0 { bnorm } else { 1.0 };
        let mut sp = vec![0.0; n4];
        self.apply(x, &mut sp);
        let mut r: Vec<f64> = rhs.iter().zip(&sp).map(|(b, s)| b - s).collect();
        let mut rel = dotp(&r, &r).sqrt() / scale;
        if rel < tol {
            return CgReport {
                iterations: 0,
                relative_residual: rel,
                converged: true,
            };
        }
        let mut z = vec![0.0; n4];
        precond(&r, &mut z);
        let mut p = z.clone();
        let mut rz = dotp(&r, &z);
        for it in 1..=max_iter {
            self.apply(&p, &mut sp);
            let psp = dotp(&p, &sp);
            if psp <= 0.0 || !psp.is_finite() {
                return CgReport {
                    iterations: it - 1,
                    relative_residual: rel,
                    converged: false,
                };
            }
            let alpha = rz / psp;
            let mut rr = 0.0;
            for i in 0..n4 {
                x[i] += alpha * p[i];
                r[i] -= alpha * sp[i];
                rr += r[i] * r[i];
            }
            rel = rr.sqrt() / scale;
            if rel < tol {
                return CgReport {
                    iterations: it,
                    relative_residual: rel,
                    converged: true,
                };
            }
            precond(&r, &mut z);
            let rz_new = dotp(&r, &z);
            let beta = rz_new / rz;
            rz = rz_new;
            for i in 0..n4 {
                p[i] = z[i] + beta * p[i];
            }
        }
        CgReport {
            iterations: max_iter,
            relative_residual: rel,
            converged: false,
        }
    }
}

/// Hedef mesh için eşleşme reddi bilgileri.
struct Rejector {
    boundary_face_edges: Vec<[bool; 3]>,
    boundary_vertex: Vec<bool>,
    faces: Vec<[u32; 3]>,
    max_distance: Option<f64>,
    cos_angle: Option<f64>,
    reject_boundary: bool,
}

impl Rejector {
    fn new(target: &TriMesh, cfg: &NicpConfig, max_distance: Option<f64>) -> Self {
        let boundary = target.boundary_edges();
        let mut boundary_vertex = vec![false; target.vertex_count()];
        for e in &boundary {
            boundary_vertex[e[0] as usize] = true;
            boundary_vertex[e[1] as usize] = true;
        }
        let is_boundary = |a: u32, b: u32| {
            let e = if a < b { [a, b] } else { [b, a] };
            boundary.binary_search(&e).is_ok()
        };
        let boundary_face_edges = target
            .faces
            .iter()
            .map(|f| {
                // Kenar k, k. köşenin karşısındaki kenardır.
                [
                    is_boundary(f[1], f[2]),
                    is_boundary(f[2], f[0]),
                    is_boundary(f[0], f[1]),
                ]
            })
            .collect();
        Self {
            boundary_face_edges,
            boundary_vertex,
            faces: target.faces.clone(),
            max_distance,
            cos_angle: cfg.normal_angle_deg.map(|d| d.to_radians().cos()),
            reject_boundary: cfg.reject_boundary,
        }
    }

    fn accepts(&self, hit: &ClosestHit, vertex_normal: Vec3) -> bool {
        if let Some(m) = self.max_distance
            && hit.distance > m
        {
            return false;
        }
        if let Some(c) = self.cos_angle {
            let vn = norm(vertex_normal);
            let hn = norm(hit.normal);
            if vn > EPS && hn > EPS && dot(vertex_normal, hit.normal) / (vn * hn) < c {
                return false;
            }
        }
        if self.reject_boundary {
            let flags = &self.boundary_face_edges[hit.face as usize];
            let face = &self.faces[hit.face as usize];
            for k in 0..3 {
                if hit.bary[k] < 1e-9 && flags[k] {
                    return false;
                }
                if hit.bary[k] > 1.0 - 1e-9 && self.boundary_vertex[face[k] as usize] {
                    return false;
                }
            }
        }
        true
    }
}

/// Her köşe için kabul edilen en yakın hedef noktası; iş parçacıkları arasında bölünür.
fn find_correspondences(
    index: &ClosestPointIndex,
    rejector: &Rejector,
    points: &[Vec3],
    normals: &[Vec3],
) -> Vec<Option<ClosestHit>> {
    let n = points.len();
    let mut hits: Vec<Option<ClosestHit>> = vec![None; n];
    let threads = std::thread::available_parallelism()
        .map(|t| t.get())
        .unwrap_or(1)
        .min(n.div_ceil(256).max(1));
    let chunk = n.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (ci, out) in hits.chunks_mut(chunk).enumerate() {
            let start = ci * chunk;
            scope.spawn(move || {
                for (k, slot) in out.iter_mut().enumerate() {
                    let i = start + k;
                    *slot = index
                        .closest(points[i])
                        .filter(|hit| rejector.accepts(hit, normals[i]));
                }
            });
        }
    });
    hits
}

fn validate(
    template: &TriMesh,
    target: &TriMesh,
    landmarks: &[NicpLandmark],
    cfg: &NicpConfig,
) -> Result<(), RegistrationError> {
    template.validate()?;
    target.validate()?;
    if template.vertex_count() == 0 || template.face_count() == 0 {
        return Err(RegistrationError::EmptyTemplate);
    }
    if target.vertex_count() == 0 || target.face_count() == 0 {
        return Err(RegistrationError::EmptyTarget);
    }
    if cfg.stiffness.is_empty() {
        return Err(RegistrationError::EmptyStiffness);
    }
    if cfg.stiffness.iter().any(|s| !(s.is_finite() && *s > 0.0)) {
        return Err(RegistrationError::InvalidConfig("sertlik > 0 olmalı"));
    }
    if cfg.iters_per_stiffness == 0 {
        return Err(RegistrationError::InvalidConfig(
            "iters_per_stiffness > 0 olmalı",
        ));
    }
    if !(cfg.gamma.is_finite() && cfg.gamma > 0.0) {
        return Err(RegistrationError::InvalidConfig("gamma > 0 olmalı"));
    }
    if !(cfg.landmark_weight.is_finite() && cfg.landmark_weight >= 0.0) {
        return Err(RegistrationError::InvalidConfig(
            "landmark_weight >= 0 olmalı",
        ));
    }
    for lm in landmarks {
        if lm.template_vertex as usize >= template.vertex_count() {
            return Err(RegistrationError::LandmarkOutOfRange {
                index: lm.template_vertex,
                vertex_count: template.vertex_count(),
            });
        }
        if !lm.target.iter().all(|c| c.is_finite()) {
            return Err(RegistrationError::InvalidConfig(
                "landmark hedefi sonlu olmalı",
            ));
        }
    }
    Ok(())
}

/// Şablonu hedef taramaya non-rigid ICP ile oturtur.
///
/// Amberg formülasyonu: köşe başına 4×3 afin `X_i`; enerji
/// `‖α (M⊗G) X‖² + ‖W (D X − U)‖² + ‖β (D_L X − U_L)‖²` (M kenar-düğüm
/// insidansı, G = diag(1,1,1,γ), D köşe başına `[x y z 1]` satırları, U en yakın
/// hedef noktalar, W 0/1 kabul ağırlıkları). Sertlik listesindeki her α için
/// `iters_per_stiffness` kez eşleşmeler güncellenip seyrek en küçük kareler
/// Jacobi önkoşullu CG ile (önceki `X` ile ısıl başlangıç) çözülür.
///
/// En az 3 landmark varsa önce şablon, landmark'lara ölçekli rigid hizalanır.
/// Landmark yoksa şablonun hedefle kabaca hizalı olduğu varsayılır. Çıktı köşeleri
/// şablon köşe sırasındadır.
pub fn nicp(
    template: &TriMesh,
    target: &TriMesh,
    landmarks: &[NicpLandmark],
    cfg: &NicpConfig,
) -> Result<NicpResult, RegistrationError> {
    nicp_with_stats(template, target, landmarks, cfg).map(|(res, _)| res)
}

/// [`nicp`] ile aynı; ek olarak aşama süreleri ve CG sayaçlarını döndürür.
pub fn nicp_with_stats(
    template: &TriMesh,
    target: &TriMesh,
    landmarks: &[NicpLandmark],
    cfg: &NicpConfig,
) -> Result<(NicpResult, NicpStats), RegistrationError> {
    let mut stats = NicpStats::default();
    validate(template, target, landmarks, cfg)?;
    let n = template.vertex_count();

    // 1. Landmark'larla başlangıç rigid hizalama.
    let mut v0 = template.positions.clone();
    if landmarks.len() >= 3 {
        let src: Vec<Vec3> = landmarks
            .iter()
            .map(|l| template.positions[l.template_vertex as usize])
            .collect();
        let tgt: Vec<Vec3> = landmarks.iter().map(|l| l.target).collect();
        let (r, t, s) = rigid_align(&src, &tgt, true);
        for p in &mut v0 {
            *p = apply_rigid(&r, t, s, *p);
        }
    }

    // 2. Normalizasyon: ağırlık merkezi orijin, RMS yarıçap 1.
    let mut c = [0.0; 3];
    for p in &v0 {
        for a in 0..3 {
            c[a] += p[a] / n as f64;
        }
    }
    let mut r2 = 0.0;
    for p in &v0 {
        r2 += (p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2) + (p[2] - c[2]).powi(2);
    }
    let rms = (r2 / n as f64).sqrt();
    let sc = if rms > EPS { 1.0 / rms } else { 1.0 };
    let to_n = |p: Vec3| [(p[0] - c[0]) * sc, (p[1] - c[1]) * sc, (p[2] - c[2]) * sc];
    let from_n = |p: Vec3| [p[0] / sc + c[0], p[1] / sc + c[1], p[2] / sc + c[2]];
    let v0n: Vec<Vec3> = v0.iter().map(|&p| to_n(p)).collect();
    let target_n = TriMesh {
        positions: target.positions.iter().map(|&p| to_n(p)).collect(),
        faces: target.faces.clone(),
        uvs: None,
        normals: None,
    };
    let index = ClosestPointIndex::new(&target_n);
    let rejector = Rejector::new(&target_n, cfg, cfg.max_distance.map(|d| d * sc));
    let lm_n: Vec<(u32, Vec3)> = landmarks
        .iter()
        .map(|l| (l.template_vertex, to_n(l.target)))
        .collect();

    // 3. Sertlik: (M⊗G)ᵀ(M⊗G) = L ⊗ G²; matris kurulmaz, Laplacian uygulanır.
    let edges = template.edges();
    let graph = Graph::new(n, &edges);
    let g = [1.0, 1.0, 1.0, cfg.gamma];

    let ncols = 4 * n;
    let mut xs: [Vec<f64>; 3] = [vec![0.0; ncols], vec![0.0; ncols], vec![0.0; ncols]];
    for i in 0..n {
        for (comp, col) in xs.iter_mut().enumerate() {
            col[4 * i + comp] = 1.0;
        }
    }
    let mut cur = v0n.clone();
    let mut work = TriMesh {
        positions: cur.clone(),
        faces: template.faces.clone(),
        uvs: None,
        normals: None,
    };

    // Landmark terimi sabit: blok köşegene bir kez eklenir.
    let mut lm_blocks: Vec<Block> = vec![[0.0; 16]; n];
    let mut lm_rhs: [Vec<f64>; 3] = [vec![0.0; ncols], vec![0.0; ncols], vec![0.0; ncols]];
    if cfg.landmark_weight > 0.0 {
        let w = cfg.landmark_weight * cfg.landmark_weight;
        for &(vi, tp) in &lm_n {
            let i = vi as usize;
            let p = v0n[i];
            let p4 = [p[0], p[1], p[2], 1.0];
            for r in 0..4 {
                for c in 0..4 {
                    lm_blocks[i][4 * r + c] += w * p4[r] * p4[c];
                }
                for (comp, col) in lm_rhs.iter_mut().enumerate() {
                    col[4 * i + r] += w * p4[r] * tp[comp];
                }
            }
        }
    }

    for &alpha in &cfg.stiffness {
        let s = [
            alpha * alpha * g[0] * g[0],
            alpha * alpha * g[1] * g[1],
            alpha * alpha * g[2] * g[2],
            alpha * alpha * g[3] * g[3],
        ];
        for _ in 0..cfg.iters_per_stiffness {
            stats.outer_iterations += 1;
            let t0 = Instant::now();
            work.positions.clone_from(&cur);
            let normals = work.compute_vertex_normals();
            let hits = find_correspondences(&index, &rejector, &cur, &normals);
            stats.correspondence_secs += t0.elapsed().as_secs_f64();

            let t1 = Instant::now();
            let mut blocks = lm_blocks.clone();
            let mut rhs = lm_rhs.clone();
            for (i, hit) in hits.iter().enumerate() {
                let Some(hit) = hit else {
                    continue;
                };
                let p = v0n[i];
                let p4 = [p[0], p[1], p[2], 1.0];
                for r in 0..4 {
                    for c in 0..4 {
                        blocks[i][4 * r + c] += p4[r] * p4[c];
                    }
                    for (comp, col) in rhs.iter_mut().enumerate() {
                        col[4 * i + r] += p4[r] * hit.point[comp];
                    }
                }
            }
            let inv_blocks: Vec<Block> = blocks
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    let mut pb = *b;
                    let deg = graph.degree(i) as f64;
                    for k in 0..4 {
                        pb[5 * k] += s[k] * deg;
                    }
                    invert_block(&pb)
                })
                .collect();
            let system = BlockSystem {
                graph: &graph,
                s,
                blocks: &blocks,
                inv_blocks: &inv_blocks,
            };
            stats.assembly_secs += t1.elapsed().as_secs_f64();

            let t2 = Instant::now();
            // Üç koordinat bileşeni bağımsız sistemlerdir; ayrı iş parçacıklarında çözülür.
            let reports: Vec<CgReport> = std::thread::scope(|scope| {
                let system = &system;
                let handles: Vec<_> = xs
                    .iter_mut()
                    .zip(&rhs)
                    .map(|(x, b)| {
                        scope.spawn(move || system.solve(b, x, cfg.cg_tol, cfg.cg_max_iter))
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().expect("CG iş parçacığı çöktü"))
                    .collect()
            });
            for rep in reports {
                stats.cg_iterations += rep.iterations;
                stats.cg_solves += 1;
            }
            stats.solve_secs += t2.elapsed().as_secs_f64();
            for i in 0..n {
                let p = [v0n[i][0], v0n[i][1], v0n[i][2], 1.0];
                for comp in 0..3 {
                    let mut sum = 0.0;
                    for (k, &pk) in p.iter().enumerate() {
                        sum += pk * xs[comp][4 * i + k];
                    }
                    cur[i][comp] = sum;
                }
            }
        }
    }

    // 4. Rapor: nihai köşelerin hedef yüzeye uzaklığı.
    work.positions.clone_from(&cur);
    let normals = work.compute_vertex_normals();
    let mut per_vertex_distance = Vec::with_capacity(n);
    let mut inliers = 0_usize;
    let mut sum_sq = 0.0;
    for i in 0..n {
        match index.closest(cur[i]) {
            Some(hit) => {
                let d = hit.distance / sc;
                per_vertex_distance.push(d);
                if rejector.accepts(&hit, normals[i]) {
                    inliers += 1;
                    sum_sq += d * d;
                }
            }
            None => per_vertex_distance.push(f64::INFINITY),
        }
    }
    let result = NicpResult {
        vertices: cur.iter().map(|&p| from_n(p)).collect(),
        residual_rms: if inliers > 0 {
            (sum_sq / inliers as f64).sqrt()
        } else {
            f64::INFINITY
        },
        inlier_ratio: inliers as f64 / n as f64,
        per_vertex_distance,
    };
    Ok((result, stats))
}
