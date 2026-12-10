//! Üçgen mesh veri yapısı ve türev hesaplar.

use std::collections::{BTreeMap, BTreeSet};

use crate::error::MeshError;
use crate::{Vec2, Vec3};

/// Sıfır kabul edilen alan/uzunluk eşiği.
pub(crate) const EPS: f64 = 1e-12;

/// Vektör farkı.
pub(crate) fn sub(a: Vec3, b: Vec3) -> Vec3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

/// Vektör çapraz çarpımı.
pub(crate) fn cross(a: Vec3, b: Vec3) -> Vec3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Vektör iç çarpımı.
pub(crate) fn dot(a: Vec3, b: Vec3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// Vektör uzunluğu.
pub(crate) fn norm(a: Vec3) -> f64 {
    dot(a, a).sqrt()
}

/// Vektörü birim uzunluğa getirir; sıfıra yakın veya NaN ise `[0,0,0]` döner.
pub(crate) fn normalize_or_zero(a: Vec3) -> Vec3 {
    let n = norm(a);
    if n.is_finite() && n > EPS {
        [a[0] / n, a[1] / n, a[2] / n]
    } else {
        [0.0, 0.0, 0.0]
    }
}

/// Üçgen mesh; köşe birimi metredir.
///
/// Köşe sırası kutsaldır: hiçbir fonksiyon `positions`, `faces` veya `uvs`
/// içeriğini yeniden sıralamaz, birleştirmez veya silmez.
#[derive(Debug, Clone)]
pub struct TriMesh {
    /// Köşe koordinatları (metre). Sıra korunur.
    pub positions: Vec<Vec3>,

    /// Üçgen yüzler; her üçlü `positions` indeksleridir.
    pub faces: Vec<[u32; 3]>,

    /// İsteğe bağlı köşe doku koordinatları; uzunluğu `positions` ile aynı olmalı.
    pub uvs: Option<Vec<Vec2>>,

    /// İsteğe bağlı köşe normalleri; uzunluğu `positions` ile aynı olmalı.
    pub normals: Option<Vec<Vec3>>,
}

impl TriMesh {
    /// Yeni bir mesh oluşturur ve doğrular.
    ///
    /// `uvs` ve `normals` boş bırakılır. Doğrulama başarısızsa [`MeshError`] döner.
    pub fn new(positions: Vec<Vec3>, faces: Vec<[u32; 3]>) -> Result<Self, MeshError> {
        let mesh = Self {
            positions,
            faces,
            uvs: None,
            normals: None,
        };
        mesh.validate()?;
        Ok(mesh)
    }

    /// Mesh'i doğrular.
    ///
    /// Yüz indeksi aralık dışı, aynı indeksin bir yüzde tekrarı, `uvs`/`normals`
    /// uzunluğunun köşe sayısıyla uyuşmaması ve NaN/sonsuz koordinat hata verir.
    pub fn validate(&self) -> Result<(), MeshError> {
        let vertex_count = self.positions.len();

        for (vertex, position) in self.positions.iter().enumerate() {
            if !position.iter().all(|c| c.is_finite()) {
                return Err(MeshError::NonFinite { vertex });
            }
        }

        for (face, indices) in self.faces.iter().enumerate() {
            for &index in indices {
                if index as usize >= vertex_count {
                    return Err(MeshError::FaceIndexOutOfRange {
                        face,
                        index,
                        vertex_count,
                    });
                }
            }
            if indices[0] == indices[1] || indices[1] == indices[2] || indices[0] == indices[2] {
                return Err(MeshError::DegenerateFace { face });
            }
        }

        if let Some(uvs) = &self.uvs
            && uvs.len() != vertex_count
        {
            return Err(MeshError::AttributeLength {
                name: "uvs",
                expected: vertex_count,
                got: uvs.len(),
            });
        }

        if let Some(normals) = &self.normals
            && normals.len() != vertex_count
        {
            return Err(MeshError::AttributeLength {
                name: "normals",
                expected: vertex_count,
                got: normals.len(),
            });
        }

        Ok(())
    }

    /// Köşe sayısı.
    pub fn vertex_count(&self) -> usize {
        self.positions.len()
    }

    /// Yüz sayısı.
    pub fn face_count(&self) -> usize {
        self.faces.len()
    }

    /// Eksen hizalı sınır kutusu `(min, max)`; boş mesh için `None`.
    pub fn bounding_box(&self) -> Option<(Vec3, Vec3)> {
        let mut iter = self.positions.iter();
        let first = *iter.next()?;
        let mut min = first;
        let mut max = first;
        for p in iter {
            for axis in 0..3 {
                min[axis] = min[axis].min(p[axis]);
                max[axis] = max[axis].max(p[axis]);
            }
        }
        Some((min, max))
    }

    /// Yüz normalleri; birim uzunlukta, sıfır alanlı yüzde `[0,0,0]`.
    ///
    /// Sonuç sırası `faces` sırasıyla aynıdır.
    pub fn face_normals(&self) -> Vec<Vec3> {
        self.faces
            .iter()
            .map(|&[a, b, c]| {
                let pa = self.positions[a as usize];
                let pb = self.positions[b as usize];
                let pc = self.positions[c as usize];
                normalize_or_zero(cross(sub(pb, pa), sub(pc, pa)))
            })
            .collect()
    }

    /// Yüz alanları; sırası `faces` sırasıyla aynıdır.
    pub fn face_areas(&self) -> Vec<f64> {
        self.faces
            .iter()
            .map(|&[a, b, c]| {
                let pa = self.positions[a as usize];
                let pb = self.positions[b as usize];
                let pc = self.positions[c as usize];
                0.5 * norm(cross(sub(pb, pa), sub(pc, pa)))
            })
            .collect()
    }

    /// Alan ağırlıklı köşe normalleri.
    ///
    /// Her yüzün (normalize edilmemiş) çapraz çarpımı üç köşesine eklenir, sonra
    /// toplam normalize edilir. Yalnız sıfır alanlı yüzlere bağlı köşede `[0,0,0]`
    /// döner. Sonuç sırası `positions` sırasıyla aynıdır.
    pub fn compute_vertex_normals(&self) -> Vec<Vec3> {
        let mut accumulated = vec![[0.0_f64; 3]; self.positions.len()];

        for &[a, b, c] in &self.faces {
            let pa = self.positions[a as usize];
            let pb = self.positions[b as usize];
            let pc = self.positions[c as usize];
            let weighted = cross(sub(pb, pa), sub(pc, pa));
            for index in [a, b, c] {
                let target = &mut accumulated[index as usize];
                target[0] += weighted[0];
                target[1] += weighted[1];
                target[2] += weighted[2];
            }
        }

        accumulated.into_iter().map(normalize_or_zero).collect()
    }

    /// Köşe normallerini hesaplayıp `normals` alanını doldurur.
    ///
    /// `positions`, `faces` ve `uvs` değişmez.
    pub fn with_vertex_normals(mut self) -> Self {
        self.normals = Some(self.compute_vertex_normals());
        self
    }

    /// Benzersiz kenarlar; her kenar `(küçük, büyük)` sıralı ve liste sıralıdır.
    pub fn edges(&self) -> Vec<[u32; 2]> {
        let mut set = BTreeSet::new();
        for &[a, b, c] in &self.faces {
            for (i, j) in [(a, b), (b, c), (c, a)] {
                set.insert(if i < j { [i, j] } else { [j, i] });
            }
        }
        set.into_iter().collect()
    }

    /// Yalnızca bir yüze ait (sınır) kenarlar; aynı biçimde sıralıdır.
    pub fn boundary_edges(&self) -> Vec<[u32; 2]> {
        let mut counts: BTreeMap<[u32; 2], usize> = BTreeMap::new();
        for &[a, b, c] in &self.faces {
            for (i, j) in [(a, b), (b, c), (c, a)] {
                let edge = if i < j { [i, j] } else { [j, i] };
                *counts.entry(edge).or_insert(0) += 1;
            }
        }
        counts
            .into_iter()
            .filter_map(|(edge, count)| (count == 1).then_some(edge))
            .collect()
    }

    /// Her köşenin komşuları; sıralı ve tekrarsızdır.
    ///
    /// Sonuç sırası `positions` sırasıyla aynıdır.
    pub fn vertex_neighbors(&self) -> Vec<Vec<u32>> {
        let mut neighbors = vec![Vec::new(); self.positions.len()];
        for edge in self.edges() {
            neighbors[edge[0] as usize].push(edge[1]);
            neighbors[edge[1] as usize].push(edge[0]);
        }
        for list in &mut neighbors {
            list.sort_unstable();
            list.dedup();
        }
        neighbors
    }
}
