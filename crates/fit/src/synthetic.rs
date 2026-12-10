//! Sentetik fit fikstürleri (SER-3): bilinen parametrelerden hedef üretimi.
//!
//! [`make_case`], tohumdan şekil/ifade katsayıları çeker, modeli değerlendirir,
//! yüzü kameraya bakacak biçimde yerleştirir, landmark'ları izdüşürür ve CPU
//! render'ından görünürlük ile silüet maskesini çıkarır. Aynı tohum aynı
//! çıktıyı verir.

use nalgebra::Matrix3;
use naso_facemodel::{FaceModel, FaceParams, rodrigues};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

use crate::embedding::LandmarkEmbedding;
use crate::problem::{mat3_from_array, mat3_to_array};
use crate::rng::SplitMix64;

/// Kamera ile yüz merkezi arasındaki mesafe, metre.
const FACE_DISTANCE: f64 = 0.5;
/// Landmark görünürlüğünde derinlik toleransı, metre.
const DEPTH_TOLERANCE: f64 = 1e-3;

/// Sentetik vaka yapılandırması.
#[derive(Debug, Clone, PartialEq)]
pub struct SyntheticConfig {
    /// Rastgelelik tohumu.
    pub seed: u64,
    /// Landmark sayısı.
    pub landmark_count: usize,
    /// Şekil katsayılarının standart sapması.
    pub shape_sigma: f64,
    /// İfade katsayılarının standart sapması.
    pub expr_sigma: f64,
    /// Landmark piksel gürültüsünün standart sapması.
    pub pixel_noise: f64,
    /// Yüzün yaw açısı, derece (model y ekseni).
    pub yaw_deg: f64,
    /// Yüzün pitch açısı, derece (model x ekseni).
    pub pitch_deg: f64,
    /// Yüzün roll açısı, derece (model z ekseni).
    pub roll_deg: f64,
    /// Görüntü genişliği.
    pub width: u32,
    /// Görüntü yüksekliği.
    pub height: u32,
}

impl Default for SyntheticConfig {
    fn default() -> Self {
        Self {
            seed: 1,
            landmark_count: 68,
            shape_sigma: 1.0,
            expr_sigma: 0.5,
            pixel_noise: 0.0,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            width: 640,
            height: 480,
        }
    }
}

/// Bilinen gerçeklikli sentetik fit vakası.
#[derive(Debug, Clone)]
pub struct SyntheticCase {
    /// Gerçek model parametreleri (poz ve öteleme sıfır).
    pub truth: FaceParams,
    /// Gerçek kamera: `p_c = R·p_w + t`, yüz kameraya bakar.
    pub camera: Camera,
    /// Landmark gömmesi.
    pub embedding: LandmarkEmbedding,
    /// Gürültü eklenmiş landmark pikselleri.
    pub landmarks_2d: Vec<[f64; 2]>,
    /// Landmark'ın CPU render'ında görünür olup olmadığı.
    pub visible: Vec<bool>,
    /// CPU silüet maskesi (`width·height`, 1 = mesh).
    pub silhouette: Vec<u8>,
    /// Model uzayında gerçek köşeler.
    pub true_vertices: Vec<[f64; 3]>,
}

fn axis_rotation(axis: usize, degrees: f64) -> Matrix3<f64> {
    let mut vector = [0.0; 3];
    vector[axis] = degrees.to_radians();
    mat3_from_array(&rodrigues(vector))
}

/// Yapılandırmadan sentetik vaka üretir.
///
/// Yüz `+z` yönüne bakar; kamera yüzü karşıdan görecek biçimde kurulur
/// (taban dönüş `diag(1,-1,-1)`), ardından yaw/pitch/roll uygulanır. `fx = fy =
/// 1.2·width`, yüz merkezi kameradan 0,5 m uzaktadır. Landmark görünürlüğü,
/// landmark'ın yüzünün `face_id` haritasında (veya aynı derinlikte) görünmesidir.
///
/// # Panics
///
/// Model değerlendirmesi veya render başarısız olursa (geçerli bir modelde
/// olmaz).
pub fn make_case(model: &FaceModel, cfg: &SyntheticConfig) -> SyntheticCase {
    let mut rng = SplitMix64::new(cfg.seed);
    let mut truth = FaceParams::zeros(model);
    for value in &mut truth.shape {
        *value = rng.normal_scaled(cfg.shape_sigma);
    }
    for value in &mut truth.expression {
        *value = rng.normal_scaled(cfg.expr_sigma);
    }
    let output = model
        .evaluate(&truth)
        .expect("sentetik parametreler geçerli olmalı");
    let true_vertices = output.vertices;

    let embedding = LandmarkEmbedding::random(
        model,
        cfg.landmark_count,
        cfg.seed.wrapping_mul(0x9E37_79B9).wrapping_add(7),
    );

    // Kamera: yüz merkezi optik ekseni üzerinde, FACE_DISTANCE uzakta.
    let model_rotation = axis_rotation(1, cfg.yaw_deg)
        * axis_rotation(0, cfg.pitch_deg)
        * axis_rotation(2, cfg.roll_deg);
    let base = Matrix3::new(1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, -1.0);
    let rotation = base * model_rotation;
    let count = true_vertices.len() as f64;
    let center = true_vertices.iter().fold([0.0; 3], |mut acc, v| {
        for axis in 0..3 {
            acc[axis] += v[axis] / count;
        }
        acc
    });
    let rotated_center = rotation * nalgebra::Vector3::from_row_slice(&center);
    let camera = Camera {
        fx: 1.2 * cfg.width as f64,
        fy: 1.2 * cfg.width as f64,
        cx: cfg.width as f64 * 0.5,
        cy: cfg.height as f64 * 0.5,
        width: cfg.width,
        height: cfg.height,
        rotation: mat3_to_array(&rotation),
        translation: [
            -rotated_center[0],
            -rotated_center[1],
            FACE_DISTANCE - rotated_center[2],
        ],
    };

    let mesh = naso_mesh::TriMesh::new(true_vertices.clone(), model.faces().to_vec())
        .expect("model köşeleri geçerli mesh olmalı");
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
        .expect("sentetik render başarısız");

    let positions = embedding.positions(&true_vertices);
    let mut landmarks_2d = Vec::with_capacity(positions.len());
    let mut visible = Vec::with_capacity(positions.len());
    for (landmark, position) in positions.iter().enumerate() {
        let (pixel, depth) = camera
            .project(*position)
            .expect("landmark kameranın önünde olmalı");
        let (px, py) = (pixel[0].floor(), pixel[1].floor());
        let inside = px >= 0.0 && py >= 0.0 && px < cfg.width as f64 && py < cfg.height as f64;
        let is_visible = inside && {
            let index = render.index(px as u32, py as u32);
            render.face_id[index] == embedding.faces[landmark]
                || (render.depth[index] as f64) >= depth - DEPTH_TOLERANCE
        };
        visible.push(is_visible);
        landmarks_2d.push([
            pixel[0] + rng.normal_scaled(cfg.pixel_noise),
            pixel[1] + rng.normal_scaled(cfg.pixel_noise),
        ]);
    }

    SyntheticCase {
        truth,
        camera,
        embedding,
        landmarks_2d,
        visible,
        silhouette: render.silhouette,
        true_vertices,
    }
}

/// Çok görüntülü vakada tek bir görüntü.
#[derive(Debug, Clone)]
pub struct SyntheticView {
    /// Bu görüntünün gerçek ifade katsayıları.
    pub truth_expression: Vec<f64>,
    /// Gerçek kamera: `p_c = R·p_w + t`.
    pub camera: Camera,
    /// Gürültü eklenmiş landmark pikselleri.
    pub landmarks_2d: Vec<[f64; 2]>,
    /// Landmark'ın CPU render'ında görünür olup olmadığı.
    pub visible: Vec<bool>,
    /// CPU silüet maskesi (`width·height`, 1 = mesh).
    pub silhouette: Vec<u8>,
    /// Model uzayında bu görüntünün gerçek köşeleri.
    pub true_vertices: Vec<[f64; 3]>,
}

/// Ortak kimlikli çok görüntülü sentetik vaka.
#[derive(Debug, Clone)]
pub struct MultiViewCase {
    /// Tüm görüntülerde ortak gerçek şekil katsayıları.
    pub truth_shape: Vec<f64>,
    /// Landmark gömmesi (tüm görüntülerde ortak).
    pub embedding: LandmarkEmbedding,
    /// Görüntüler (`yaws_deg` sırasıyla).
    pub views: Vec<SyntheticView>,
}

/// Ortak `β`, görüntü başına küçük ifade ve kamera ile çok görüntülü vaka üretir.
///
/// `yaws_deg[k]`, `k`. görüntünün yaw açısıdır (`cfg.yaw_deg` yok sayılır;
/// `pitch_deg`, `roll_deg`, boyut ve gürültü `cfg`'den alınır). Her görüntünün
/// ifadesi `N(0, (0,5·expr_sigma)²)`'dir. Aynı tohum aynı çıktıyı verir.
///
/// # Panics
///
/// Model değerlendirmesi veya render başarısız olursa (geçerli bir modelde
/// olmaz).
pub fn make_multiview_case(
    model: &FaceModel,
    cfg: &SyntheticConfig,
    yaws_deg: &[f64],
) -> MultiViewCase {
    let mut rng = SplitMix64::new(cfg.seed);
    let mut truth_shape = vec![0.0; model.shape_count()];
    for value in &mut truth_shape {
        *value = rng.normal_scaled(cfg.shape_sigma);
    }
    let embedding = LandmarkEmbedding::random(
        model,
        cfg.landmark_count,
        cfg.seed.wrapping_mul(0x9E37_79B9).wrapping_add(7),
    );

    let views = yaws_deg
        .iter()
        .map(|&yaw| {
            let mut params = FaceParams::zeros(model);
            params.shape.clone_from(&truth_shape);
            for value in &mut params.expression {
                *value = rng.normal_scaled(0.5 * cfg.expr_sigma);
            }
            let true_vertices = model
                .evaluate(&params)
                .expect("sentetik parametreler geçerli olmalı")
                .vertices;

            let model_rotation = axis_rotation(1, yaw)
                * axis_rotation(0, cfg.pitch_deg)
                * axis_rotation(2, cfg.roll_deg);
            let base = Matrix3::new(1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, -1.0);
            let rotation = base * model_rotation;
            let count = true_vertices.len() as f64;
            let center = true_vertices.iter().fold([0.0; 3], |mut acc, v| {
                for axis in 0..3 {
                    acc[axis] += v[axis] / count;
                }
                acc
            });
            let rotated_center = rotation * nalgebra::Vector3::from_row_slice(&center);
            let camera = Camera {
                fx: 1.2 * cfg.width as f64,
                fy: 1.2 * cfg.width as f64,
                cx: cfg.width as f64 * 0.5,
                cy: cfg.height as f64 * 0.5,
                width: cfg.width,
                height: cfg.height,
                rotation: mat3_to_array(&rotation),
                translation: [
                    -rotated_center[0],
                    -rotated_center[1],
                    FACE_DISTANCE - rotated_center[2],
                ],
            };
            let mesh = naso_mesh::TriMesh::new(true_vertices.clone(), model.faces().to_vec())
                .expect("model köşeleri geçerli mesh olmalı");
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
                .expect("sentetik render başarısız");

            let positions = embedding.positions(&true_vertices);
            let mut landmarks_2d = Vec::with_capacity(positions.len());
            let mut visible = Vec::with_capacity(positions.len());
            for (landmark, position) in positions.iter().enumerate() {
                let (pixel, depth) = camera
                    .project(*position)
                    .expect("landmark kameranın önünde olmalı");
                let (px, py) = (pixel[0].floor(), pixel[1].floor());
                let inside =
                    px >= 0.0 && py >= 0.0 && px < cfg.width as f64 && py < cfg.height as f64;
                let is_visible = inside && {
                    let index = render.index(px as u32, py as u32);
                    render.face_id[index] == embedding.faces[landmark]
                        || (render.depth[index] as f64) >= depth - DEPTH_TOLERANCE
                };
                visible.push(is_visible);
                landmarks_2d.push([
                    pixel[0] + rng.normal_scaled(cfg.pixel_noise),
                    pixel[1] + rng.normal_scaled(cfg.pixel_noise),
                ]);
            }
            SyntheticView {
                truth_expression: params.expression,
                camera,
                landmarks_2d,
                visible,
                silhouette: render.silhouette,
                true_vertices,
            }
        })
        .collect();

    MultiViewCase {
        truth_shape,
        embedding,
        views,
    }
}
