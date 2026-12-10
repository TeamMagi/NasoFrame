//! Test ve geliştirme için sentetik, FLAME benzeri küçük model üretimi.
//!
//! Gerçek FLAME 2023 Open dosyaları eklenene kadar yükleyici ve LBS, aynı veri
//! yapısına sahip bu küçük modelle geliştirilip test edilir. Üretim tamamen
//! deterministiktir: aynı `seed` her zaman aynı modeli (ve aynı `.nfm`
//! baytlarını) verir. Dış crate kullanılmaz; rastgelelik sabit bir LCG'dir.

use std::f64::consts::{PI, TAU};

use crate::FaceModel;

/// Modeldeki eklem sayısı.
const JOINT_COUNT: usize = 5;
/// Şekil bileşeni sayısı.
const SHAPE_COUNT: usize = 10;
/// İfade bileşeni sayısı.
const EXPR_COUNT: usize = 5;
/// Küre çevresindeki halka sayısı (kutuplar hariç).
const RINGS: usize = 12;
/// Her halkadaki köşe sayısı.
const SEGMENTS: usize = 20;
/// Elipsoid yarıçapları `(x, y, z)`, metre.
const RADII: [f64; 3] = [0.08, 0.11, 0.09];

/// Eklem bağlantı noktaları (göğüs/baş ekseni), metre.
const ANCHORS: [[f64; 3]; JOINT_COUNT] = [
    [0.0, 0.02, -0.06],
    [0.0, -0.085, -0.005],
    [0.0, -0.075, 0.055],
    [0.033, 0.015, 0.05],
    [-0.033, 0.015, 0.05],
];

/// Ağırlık çekirdeklerinin yarıçapları, metre.
const KERNEL_RADII: [f64; JOINT_COUNT] = [0.33, 0.13, 0.11, 0.07, 0.07];

/// Ağırlık çekirdeklerinin göreli gücü.
const KERNEL_SCALE: [f64; JOINT_COUNT] = [0.3, 1.0, 1.2, 1.4, 1.4];

/// Sabit tohumlu doğrusal eşlemeli üreteç (LCG).
struct Lcg {
    state: u64,
}

impl Lcg {
    /// Tohumdan üreteç kurar.
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9E37_79B9_7F4A_7C15),
        }
    }

    /// 64 bit rastgele değer üretir.
    fn next_u64(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        self.state
    }

    /// `[lo, hi)` aralığında düzgün dağılmış değer üretir.
    fn uniform(&mut self, lo: f64, hi: f64) -> f64 {
        let unit = (self.next_u64() >> 11) as f64 / (1_u64 << 53) as f64;
        lo + (hi - lo) * unit
    }
}

/// Köşe farkı.
fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}

/// Halka `ring` (1..RINGS), dilim `segment` köşesinin sırası.
fn ring_vertex(ring: usize, segment: usize) -> u32 {
    (1 + (ring - 1) * SEGMENTS + segment % SEGMENTS) as u32
}

/// Elipsoid üzerinde UV küre benzeri kapalı yüzey üretir. Yüzler dışa bakar (sağ el kuralı, işaretli hacim > 0).
fn sphere() -> (Vec<[f64; 3]>, Vec<[u32; 3]>) {
    let mut vertices = Vec::with_capacity(1 + (RINGS - 1) * SEGMENTS + 1);
    vertices.push([0.0, RADII[1], 0.0]);

    for ring in 1..RINGS {
        let theta = PI * ring as f64 / RINGS as f64;
        let (sin_theta, cos_theta) = theta.sin_cos();
        for segment in 0..SEGMENTS {
            let phi = TAU * segment as f64 / SEGMENTS as f64;
            let (sin_phi, cos_phi) = phi.sin_cos();
            vertices.push([
                RADII[0] * sin_theta * cos_phi,
                RADII[1] * cos_theta,
                RADII[2] * sin_theta * sin_phi,
            ]);
        }
    }

    let south = vertices.len() as u32;
    vertices.push([0.0, -RADII[1], 0.0]);

    let mut faces = Vec::with_capacity(2 * SEGMENTS + (RINGS - 2) * 2 * SEGMENTS);
    for segment in 0..SEGMENTS {
        faces.push([0, ring_vertex(1, segment + 1), ring_vertex(1, segment)]);
    }
    for ring in 1..RINGS - 1 {
        for segment in 0..SEGMENTS {
            let a = ring_vertex(ring, segment);
            let a_next = ring_vertex(ring, segment + 1);
            let b = ring_vertex(ring + 1, segment);
            let b_next = ring_vertex(ring + 1, segment + 1);
            faces.push([a, b_next, b]);
            faces.push([a, a_next, b_next]);
        }
    }
    for segment in 0..SEGMENTS {
        faces.push([
            south,
            ring_vertex(RINGS - 1, segment),
            ring_vertex(RINGS - 1, segment + 1),
        ]);
    }

    (vertices, faces)
}

/// Her eklem için en yakın dört köşenin ortalamasını alan regresörü kurar.
fn regressor(template: &[[f64; 3]]) -> Vec<f64> {
    let vertex_count = template.len();
    let mut regressor = vec![0.0_f64; JOINT_COUNT * vertex_count];

    for joint in 0..JOINT_COUNT {
        let anchor = ANCHORS[joint];
        let mut nearest: Vec<(f64, usize)> = template
            .iter()
            .enumerate()
            .map(|(index, &vertex)| (distance(vertex, anchor), index))
            .collect();
        nearest.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let weight = 1.0 / 4.0;
        let row = &mut regressor[joint * vertex_count..(joint + 1) * vertex_count];
        for &(_, index) in nearest.iter().take(4) {
            row[index] = weight;
        }
    }

    regressor
}

/// Konuma göre yumuşak, satır toplamı 1 olan deri ağırlıkları üretir.
fn skin_weights(template: &[[f64; 3]]) -> Vec<f64> {
    let vertex_count = template.len();
    let mut weights = vec![0.0_f64; vertex_count * JOINT_COUNT];

    for (vi, &vertex) in template.iter().enumerate() {
        let mut scores = [0.0_f64; JOINT_COUNT];
        let mut sum = 0.0;
        for (joint, score) in scores.iter_mut().enumerate() {
            let t = 1.0 - distance(vertex, ANCHORS[joint]) / KERNEL_RADII[joint];
            if t > 0.0 {
                *score = KERNEL_SCALE[joint] * t * t;
                sum += *score;
            }
        }
        if sum <= 0.0 {
            scores[0] = 1.0;
            sum = 1.0;
        }
        let row = &mut weights[vi * JOINT_COUNT..(vi + 1) * JOINT_COUNT];
        for (weight, &score) in row.iter_mut().zip(scores.iter()) {
            *weight = score / sum;
        }
    }

    weights
}

/// Tohumdan deterministik, FLAME benzeri küçük bir model üretir.
///
/// Yapı: 5 eklem (0 kök/global, 1 boyun → 0, 2 çene → 1, 3 sol göz → 1,
/// 4 sağ göz → 1), ~200–600 köşeli kapalı elipsoid yüzey, `S = 10` şekil,
/// `E = 5` ifade bileşeni ve 3 barycentric landmark.
pub fn tiny_model(seed: u64) -> FaceModel {
    let (template, faces) = sphere();
    let vertex_count = template.len();
    let joint_count = JOINT_COUNT;

    let mut rng = Lcg::new(seed);
    let mut shapedirs = vec![0.0_f64; vertex_count * 3 * SHAPE_COUNT];
    for value in &mut shapedirs {
        *value = rng.uniform(-0.005, 0.005);
    }
    let mut exprdirs = vec![0.0_f64; vertex_count * 3 * EXPR_COUNT];
    for value in &mut exprdirs {
        *value = rng.uniform(-0.005, 0.005);
    }
    let posedir_count = 9 * (joint_count - 1);
    let mut posedirs = vec![0.0_f64; vertex_count * 3 * posedir_count];
    for value in &mut posedirs {
        *value = rng.uniform(-0.0005, 0.0005);
    }

    let parents = vec![-1, 0, 1, 1, 1];
    let j_regressor = regressor(&template);
    let weights = skin_weights(&template);

    let landmark_faces = vec![0_u32, (faces.len() / 2) as u32, (faces.len() - 1) as u32];
    let landmark_bary = vec![
        [1.0 / 3.0, 1.0 / 3.0, 1.0 / 3.0],
        [0.2, 0.3, 0.5],
        [0.5, 0.25, 0.25],
    ];

    let model = FaceModel {
        source: "sentetik tiny_model (NasoFrame test verisi)".to_owned(),
        license: "CC0-1.0 (sentetik test verisi)".to_owned(),
        vertex_count,
        joint_count,
        shape_count: SHAPE_COUNT,
        expr_count: EXPR_COUNT,
        v_template: template,
        faces,
        shapedirs,
        exprdirs,
        posedirs,
        j_regressor,
        parents,
        weights,
        lmk_faces_idx: Some(landmark_faces),
        lmk_bary_coords: Some(landmark_bary),
    };

    // Mesh doğrulaması üretimin bir parçasıdır; hata varsa burada görünür.
    model
        .template_mesh()
        .validate()
        .expect("sentetik model mesh'i geçerli olmalı");

    model
}
