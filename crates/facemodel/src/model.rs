//! Model veri yapısı, `.nfm` yükleme/yazma ve doğrulama.

use std::path::Path;

use crate::error::FaceModelError;
use crate::nfm::{self, Dtype, WriteArray};
use crate::{FaceOutput, FaceParams};

/// Ağırlık satırı toplamı için kabul edilen sapma.
const WEIGHT_SUM_TOLERANCE: f64 = 1e-3;

/// Landmark barycentric koordinatı toplamı için kabul edilen sapma.
const BARY_TOLERANCE: f64 = 1e-5;

/// FLAME tarzı doğrusal şekil modeli.
///
/// Yapı, FLAME 2023 Open ile aynıdır: şablon köşeler, üçgen yüzler, şekil ve
/// ifade tabanları, poz düzeltme tabanları, eklem regresörü, iskelet ve deri
/// ağırlıkları. Tüm uzunluklar metredir; dizi düzenleri C-order'dır.
#[derive(Debug, Clone)]
pub struct FaceModel {
    pub(crate) source: String,
    pub(crate) license: String,
    pub(crate) vertex_count: usize,
    pub(crate) joint_count: usize,
    pub(crate) shape_count: usize,
    pub(crate) expr_count: usize,
    pub(crate) v_template: Vec<[f64; 3]>,
    pub(crate) faces: Vec<[u32; 3]>,
    /// `[N,3,S]` düzleştirilmiş (satır ana).
    pub(crate) shapedirs: Vec<f64>,
    /// `[N,3,E]` düzleştirilmiş.
    pub(crate) exprdirs: Vec<f64>,
    /// `[N,3,P]`, `P = 9*(J-1)`.
    pub(crate) posedirs: Vec<f64>,
    /// `[J,N]` düzleştirilmiş.
    pub(crate) j_regressor: Vec<f64>,
    /// `[J]`; kök için -1.
    pub(crate) parents: Vec<i32>,
    /// `[N,J]` düzleştirilmiş.
    pub(crate) weights: Vec<f64>,
    /// `[L]` landmark yüz indeksleri.
    pub(crate) lmk_faces_idx: Option<Vec<u32>>,
    /// `[L,3]` landmark barycentric koordinatları.
    pub(crate) lmk_bary_coords: Option<Vec<[f64; 3]>>,
}

/// İki boyutlu şeklin son boyutu 3 olmalı; ilk boyutu döndürür.
fn rows_of_vec3(name: &str, shape: &[usize]) -> Result<usize, FaceModelError> {
    if shape.len() != 2 || shape[1] != 3 {
        return Err(FaceModelError::InvalidShape {
            name: name.to_owned(),
            expected: "[N,3]".to_owned(),
            got: shape.to_vec(),
        });
    }
    Ok(shape[0])
}

/// Üç boyutlu şeklin son boyutu 3 olmalı; ilk iki boyutu döndürür.
fn rows_of_vec3_basis(name: &str, shape: &[usize]) -> Result<(usize, usize), FaceModelError> {
    if shape.len() != 3 || shape[1] != 3 {
        return Err(FaceModelError::InvalidShape {
            name: name.to_owned(),
            expected: "[N,3,K]".to_owned(),
            got: shape.to_vec(),
        });
    }
    Ok((shape[0], shape[2]))
}

/// İki boyutlu şeklin boyutlarını döndürür.
fn rows_cols(name: &str, shape: &[usize]) -> Result<(usize, usize), FaceModelError> {
    if shape.len() != 2 {
        return Err(FaceModelError::InvalidShape {
            name: name.to_owned(),
            expected: "[A,B]".to_owned(),
            got: shape.to_vec(),
        });
    }
    Ok((shape[0], shape[1]))
}

/// Tek boyutlu şeklin uzunluğunu döndürür.
fn length(name: &str, shape: &[usize]) -> Result<usize, FaceModelError> {
    if shape.len() != 1 {
        return Err(FaceModelError::InvalidShape {
            name: name.to_owned(),
            expected: "[K]".to_owned(),
            got: shape.to_vec(),
        });
    }
    Ok(shape[0])
}

impl FaceModel {
    /// `.nfm` baytlarından model yükler.
    ///
    /// Magic, başlık, dizi boyutları, yüz indeksleri, iskelet ve ağırlık
    /// toplamları doğrulanır. Bozuk dosyada panik yerine hata döner.
    pub fn from_nfm_bytes(b: &[u8]) -> Result<Self, FaceModelError> {
        let file = nfm::parse(b)?;

        let template_view = file.view("v_template")?;
        let n = rows_of_vec3("v_template", &template_view.shape)?;
        if n == 0 {
            return Err(FaceModelError::InvalidModel {
                reason: "v_template boş (köşe sayısı 0)".to_owned(),
            });
        }
        let template_flat = template_view.floats("v_template")?;
        let v_template: Vec<[f64; 3]> = template_flat.as_chunks::<3>().0.to_vec();

        let faces_view = file.view("faces")?;
        let (face_count, _) = rows_cols("faces", &faces_view.shape)?;
        if faces_view.shape[1] != 3 {
            return Err(FaceModelError::InvalidShape {
                name: "faces".to_owned(),
                expected: "[F,3]".to_owned(),
                got: faces_view.shape.clone(),
            });
        }
        let faces_flat = faces_view.u32s("faces")?;
        let faces: Vec<[u32; 3]> = faces_flat.as_chunks::<3>().0.to_vec();
        for (face, indices) in faces.iter().enumerate() {
            for &index in indices {
                if index as usize >= n {
                    return Err(FaceModelError::FaceIndexOutOfRange {
                        face,
                        index,
                        vertex_count: n,
                    });
                }
            }
        }

        let shapedirs_view = file.view("shapedirs")?;
        let (shape_rows, shape_count) = rows_of_vec3_basis("shapedirs", &shapedirs_view.shape)?;
        if shape_rows != n {
            return Err(FaceModelError::InvalidShape {
                name: "shapedirs".to_owned(),
                expected: format!("[{n},3,S]"),
                got: shapedirs_view.shape.clone(),
            });
        }
        let shapedirs = shapedirs_view.floats("shapedirs")?;

        let exprdirs_view = file.view("exprdirs")?;
        let (expr_rows, expr_count) = rows_of_vec3_basis("exprdirs", &exprdirs_view.shape)?;
        if expr_rows != n {
            return Err(FaceModelError::InvalidShape {
                name: "exprdirs".to_owned(),
                expected: format!("[{n},3,E]"),
                got: exprdirs_view.shape.clone(),
            });
        }
        let exprdirs = exprdirs_view.floats("exprdirs")?;

        let parents_view = file.view("parents")?;
        let joint_count = length("parents", &parents_view.shape)?;
        if joint_count == 0 {
            return Err(FaceModelError::InvalidModel {
                reason: "parents boş (eklem sayısı 0)".to_owned(),
            });
        }
        let parents = parents_view.i32s("parents")?;
        for (joint, &parent) in parents.iter().enumerate() {
            let valid = if joint == 0 {
                parent == -1
            } else {
                parent >= 0 && (parent as usize) < joint
            };
            if !valid {
                return Err(FaceModelError::InvalidParent { joint, parent });
            }
        }

        let posedir_count = 9 * (joint_count - 1);
        let posedirs_view = file.view("posedirs")?;
        let (posedir_rows, posedir_cols) = rows_of_vec3_basis("posedirs", &posedirs_view.shape)?;
        if posedir_rows != n || posedir_cols != posedir_count {
            return Err(FaceModelError::InvalidShape {
                name: "posedirs".to_owned(),
                expected: format!("[{n},3,{posedir_count}]"),
                got: posedirs_view.shape.clone(),
            });
        }
        let posedirs = posedirs_view.floats("posedirs")?;

        let regressor_view = file.view("j_regressor")?;
        let (reg_joints, reg_vertices) = rows_cols("j_regressor", &regressor_view.shape)?;
        if reg_joints != joint_count || reg_vertices != n {
            return Err(FaceModelError::InvalidShape {
                name: "j_regressor".to_owned(),
                expected: format!("[{joint_count},{n}]"),
                got: regressor_view.shape.clone(),
            });
        }
        let j_regressor = regressor_view.floats("j_regressor")?;

        let weights_view = file.view("weights")?;
        let (weight_vertices, weight_joints) = rows_cols("weights", &weights_view.shape)?;
        if weight_vertices != n || weight_joints != joint_count {
            return Err(FaceModelError::InvalidShape {
                name: "weights".to_owned(),
                expected: format!("[{n},{joint_count}]"),
                got: weights_view.shape.clone(),
            });
        }
        let weights = weights_view.floats("weights")?;
        for (vertex, row) in weights.chunks_exact(joint_count).enumerate() {
            let sum: f64 = row.iter().sum();
            if (sum - 1.0).abs() > WEIGHT_SUM_TOLERANCE {
                return Err(FaceModelError::WeightsNotNormalized { vertex, sum });
            }
        }

        let (lmk_faces_idx, lmk_bary_coords) = match (
            file.arrays.contains_key("lmk_faces_idx"),
            file.arrays.contains_key("lmk_bary_coords"),
        ) {
            (false, false) => (None, None),
            (true, true) => {
                let face_view = file.view("lmk_faces_idx")?;
                let landmark_count = length("lmk_faces_idx", &face_view.shape)?;
                let lmk_faces_idx = face_view.u32s("lmk_faces_idx")?;
                for (landmark, &face) in lmk_faces_idx.iter().enumerate() {
                    if face as usize >= face_count {
                        return Err(FaceModelError::LandmarkFaceOutOfRange {
                            landmark,
                            index: face,
                            face_count,
                        });
                    }
                }

                let bary_view = file.view("lmk_bary_coords")?;
                let (bary_rows, bary_cols) = rows_cols("lmk_bary_coords", &bary_view.shape)?;
                if bary_rows != landmark_count || bary_cols != 3 {
                    return Err(FaceModelError::InvalidShape {
                        name: "lmk_bary_coords".to_owned(),
                        expected: format!("[{landmark_count},3]"),
                        got: bary_view.shape.clone(),
                    });
                }
                let bary_flat = bary_view.floats("lmk_bary_coords")?;
                let lmk_bary_coords: Vec<[f64; 3]> = bary_flat.as_chunks::<3>().0.to_vec();
                for (landmark, bary) in lmk_bary_coords.iter().enumerate() {
                    let sum: f64 = bary.iter().sum();
                    if (sum - 1.0).abs() > BARY_TOLERANCE {
                        return Err(FaceModelError::BarycentricNotNormalized { landmark, sum });
                    }
                }
                (Some(lmk_faces_idx), Some(lmk_bary_coords))
            }
            _ => {
                return Err(FaceModelError::InvalidModel {
                    reason: "landmark dizilerinden yalnız biri var (ikisi birlikte olmalı)"
                        .to_owned(),
                });
            }
        };

        Ok(Self {
            source: file.source,
            license: file.license,
            vertex_count: n,
            joint_count,
            shape_count,
            expr_count,
            v_template,
            faces,
            shapedirs,
            exprdirs,
            posedirs,
            j_regressor,
            parents,
            weights,
            lmk_faces_idx,
            lmk_bary_coords,
        })
    }

    /// Modeli dosyadan yükler.
    pub fn load(path: &Path) -> Result<Self, FaceModelError> {
        let bytes = std::fs::read(path)?;
        Self::from_nfm_bytes(&bytes)
    }

    /// Modeli `.nfm` baytlarına yazar.
    ///
    /// Tüm kayan nokta dizileri `f64` olarak yazılır. Çıktı deterministiktir ve
    /// [`FaceModel::from_nfm_bytes`] ile okunduğunda aynı baytları yeniden üretir.
    pub fn to_nfm_bytes(&self) -> Vec<u8> {
        let mut arrays = vec![
            WriteArray {
                name: "v_template",
                dtype: Dtype::F64,
                shape: vec![self.vertex_count, 3],
                bytes: self
                    .v_template
                    .iter()
                    .flat_map(|vertex| vertex.iter().flat_map(|c| c.to_le_bytes()))
                    .collect(),
            },
            WriteArray {
                name: "faces",
                dtype: Dtype::U32,
                shape: vec![self.faces.len(), 3],
                bytes: self
                    .faces
                    .iter()
                    .flat_map(|face| face.iter().flat_map(|i| i.to_le_bytes()))
                    .collect(),
            },
            WriteArray {
                name: "shapedirs",
                dtype: Dtype::F64,
                shape: vec![self.vertex_count, 3, self.shape_count],
                bytes: f64_bytes(&self.shapedirs),
            },
            WriteArray {
                name: "exprdirs",
                dtype: Dtype::F64,
                shape: vec![self.vertex_count, 3, self.expr_count],
                bytes: f64_bytes(&self.exprdirs),
            },
            WriteArray {
                name: "posedirs",
                dtype: Dtype::F64,
                shape: vec![self.vertex_count, 3, 9 * (self.joint_count - 1)],
                bytes: f64_bytes(&self.posedirs),
            },
            WriteArray {
                name: "j_regressor",
                dtype: Dtype::F64,
                shape: vec![self.joint_count, self.vertex_count],
                bytes: f64_bytes(&self.j_regressor),
            },
            WriteArray {
                name: "parents",
                dtype: Dtype::I32,
                shape: vec![self.joint_count],
                bytes: self.parents.iter().flat_map(|p| p.to_le_bytes()).collect(),
            },
            WriteArray {
                name: "weights",
                dtype: Dtype::F64,
                shape: vec![self.vertex_count, self.joint_count],
                bytes: f64_bytes(&self.weights),
            },
        ];

        if let (Some(faces), Some(bary)) = (&self.lmk_faces_idx, &self.lmk_bary_coords) {
            arrays.push(WriteArray {
                name: "lmk_faces_idx",
                dtype: Dtype::U32,
                shape: vec![faces.len()],
                bytes: faces.iter().flat_map(|i| i.to_le_bytes()).collect(),
            });
            arrays.push(WriteArray {
                name: "lmk_bary_coords",
                dtype: Dtype::F64,
                shape: vec![bary.len(), 3],
                bytes: bary
                    .iter()
                    .flat_map(|coord| coord.iter().flat_map(|c| c.to_le_bytes()))
                    .collect(),
            });
        }

        nfm::write(&self.source, &self.license, arrays)
    }

    /// Köşe sayısı `N`.
    pub fn vertex_count(&self) -> usize {
        self.vertex_count
    }

    /// Yüz sayısı `F`.
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// Eklem sayısı `J`.
    pub fn joint_count(&self) -> usize {
        self.joint_count
    }

    /// Şekil bileşeni sayısı `S`.
    pub fn shape_count(&self) -> usize {
        self.shape_count
    }

    /// İfade bileşeni sayısı `E`.
    pub fn expr_count(&self) -> usize {
        self.expr_count
    }

    /// Üçgen yüzler `[F,3]`; indeksler şablon köşe sırasına işaret eder.
    pub fn faces(&self) -> &[[u32; 3]] {
        &self.faces
    }

    /// Şablon (dinlenme duruşu) köşeleri `[N,3]`, metre.
    pub fn template(&self) -> &[[f64; 3]] {
        &self.v_template
    }

    /// İskelet ebeveyn tablosu `[J]`; kök -1, diğerleri kendinden küçük indeks.
    pub fn parents(&self) -> &[i32] {
        &self.parents
    }

    /// Şekil tabanları `[N,3,S]`, düzleştirilmiş (satır ana).
    pub fn shapedirs(&self) -> &[f64] {
        &self.shapedirs
    }

    /// İfade tabanları `[N,3,E]`, düzleştirilmiş (satır ana).
    pub fn exprdirs(&self) -> &[f64] {
        &self.exprdirs
    }

    /// Poz düzeltme tabanları `[N,3,9*(J-1)]`, düzleştirilmiş (satır ana).
    pub fn posedirs(&self) -> &[f64] {
        &self.posedirs
    }

    /// Eklem regresörü `[J,N]`, düzleştirilmiş (satır ana).
    pub fn j_regressor(&self) -> &[f64] {
        &self.j_regressor
    }

    /// Deri ağırlıkları `[N,J]`, düzleştirilmiş (satır ana).
    pub fn weights(&self) -> &[f64] {
        &self.weights
    }

    /// Landmark yüz indeksleri `[L]`; gömme yoksa `None`.
    pub fn landmark_faces(&self) -> Option<&[u32]> {
        self.lmk_faces_idx.as_deref()
    }

    /// Landmark barycentric koordinatları `[L,3]`; gömme yoksa `None`.
    pub fn landmark_bary_coords(&self) -> Option<&[[f64; 3]]> {
        self.lmk_bary_coords.as_deref()
    }

    /// Modelin kaynağı (başlıktan).
    pub fn source(&self) -> &str {
        &self.source
    }

    /// Modelin lisansı (başlıktan).
    pub fn license(&self) -> &str {
        &self.license
    }

    /// Poz tabanları sıfırlanmış bir kopya döndürür.
    ///
    /// Katı dönüşüm davranışını sınamak için kullanılır; diğer alanlar aynıdır.
    pub fn with_posedirs_zeroed(&self) -> Self {
        let mut copy = self.clone();
        copy.posedirs.iter_mut().for_each(|value| *value = 0.0);
        copy
    }

    /// Parametrelerle modeli değerlendirir (doğrusal karma harmanlama).
    pub fn evaluate(&self, p: &FaceParams) -> Result<FaceOutput, FaceModelError> {
        crate::lbs::evaluate(self, p)
    }

    /// Landmark noktalarını barycentric gömmeden hesaplar.
    ///
    /// Gömme yoksa veya `vertices` uzunluğu köşe sayısıyla uyuşmuyorsa `None`.
    pub fn landmarks(&self, vertices: &[[f64; 3]]) -> Option<Vec<[f64; 3]>> {
        let faces = self.lmk_faces_idx.as_ref()?;
        let bary = self.lmk_bary_coords.as_ref()?;
        if vertices.len() != self.vertex_count {
            return None;
        }
        let mut out = Vec::with_capacity(faces.len());
        for (&face, coords) in faces.iter().zip(bary) {
            let triangle = self.faces.get(face as usize)?;
            let mut point = [0.0_f64; 3];
            for (corner, &weight) in triangle.iter().zip(coords) {
                let vertex = vertices[*corner as usize];
                for axis in 0..3 {
                    point[axis] += weight * vertex[axis];
                }
            }
            out.push(point);
        }
        Some(out)
    }

    /// Şablon köşelerden üçgen mesh üretir.
    ///
    /// Model yüklemede doğrulandığı için bu işlem başarısız olmaz.
    pub fn template_mesh(&self) -> naso_mesh::TriMesh {
        naso_mesh::TriMesh::new(self.v_template.clone(), self.faces.clone())
            .expect("doğrulanmış modelden üretilen mesh geçerli olmalı")
    }
}

/// `f64` dilimini little-endian baytlara çevirir.
pub(crate) fn f64_bytes(values: &[f64]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}
