//! Bölgesel alt bölümleme: seçili yüzler 1→4, sınırda kırmızı-yeşil geçiş.
//!
//! Yeni köşeler orijinal köşelerin **sabit doğrusal birleşimidir**; yoğun mesh
//! `U · v` olarak ([`Upsample`]) ifade edilir. İlk `N` köşe orijinalle aynı
//! sırada ve konumdadır (U'nun ilk `N` satırı birimdir), yeni köşeler sona
//! eklenir; köşeler asla yeniden sıralanmaz veya silinmez.
//!
//! `smooth = true` "interpolating" bir Loop varyantıdır: yeni kenar köşeleri
//! iç kenarda Loop kenar maskesiyle (3/8, 3/8, 1/8, 1/8), sınır veya düzensiz
//! (2 yüze ait olmayan) kenarda 1/2–1/2 ile hesaplanır, ancak orijinal köşeler
//! Loop köşe maskesiyle kaydırılmaz (sözleşme: ilk `N` satır birim).

use std::collections::{BTreeMap, BTreeSet};

use crate::error::MeshError;
use crate::mesh::{TriMesh, sub};
use crate::{Vec2, Vec3};

/// Yoğun köşelerin kaynak köşelerden doğrusal türetimi (seyrek matris `U`).
#[derive(Debug, Clone, PartialEq)]
pub struct Upsample {
    /// Kaynak (orijinal) köşe sayısı `N`.
    pub n_source: usize,
    /// Her yoğun köşe için `(kaynak köşe, ağırlık)`; ağırlık toplamı 1.
    /// İlk `N` satır `[(i, 1.0)]`'dır.
    pub rows: Vec<Vec<(u32, f64)>>,
}

impl Upsample {
    /// Birim eşleme (`n` köşe, her satır kendisi).
    pub fn identity(n: usize) -> Self {
        Self {
            n_source: n,
            rows: (0..n as u32).map(|i| vec![(i, 1.0)]).collect(),
        }
    }

    /// Yoğun köşe sayısı.
    pub fn n_dense(&self) -> usize {
        self.rows.len()
    }

    /// Kaynak köşe konumlarına uygular; `v.len() == n_source` olmalıdır.
    pub fn apply(&self, v: &[[f64; 3]]) -> Vec<[f64; 3]> {
        self.rows
            .iter()
            .map(|row| {
                let mut out = [0.0; 3];
                for &(i, w) in row {
                    let p = v[i as usize];
                    out[0] += w * p[0];
                    out[1] += w * p[1];
                    out[2] += w * p[2];
                }
                out
            })
            .collect()
    }

    /// Kaynak köşe başına skaler değere uygular; `x.len() == n_source` olmalıdır.
    pub fn apply_scalar(&self, x: &[f64]) -> Vec<f64> {
        self.rows
            .iter()
            .map(|row| row.iter().map(|&(i, w)| w * x[i as usize]).sum())
            .collect()
    }

    /// `self` (A→B) ardından `next` (B→C) bileşimi: A→C.
    fn compose(&self, next: &Upsample) -> Upsample {
        let rows = next
            .rows
            .iter()
            .map(|row| {
                let mut acc: BTreeMap<u32, f64> = BTreeMap::new();
                for &(j, w) in row {
                    for &(i, u) in &self.rows[j as usize] {
                        *acc.entry(i).or_insert(0.0) += w * u;
                    }
                }
                acc.into_iter().collect()
            })
            .collect();
        Upsample {
            n_source: self.n_source,
            rows,
        }
    }
}

/// Alt bölümleme sonucu.
#[derive(Debug, Clone)]
pub struct Subdivision {
    /// Yoğun mesh; ilk `N` köşe orijinalle aynıdır.
    pub mesh: TriMesh,
    /// Yoğun köşe = `upsample · orijinal köşe`.
    pub upsample: Upsample,
    /// Her yeni yüzün orijinal yüzü.
    pub face_parent: Vec<u32>,
}

/// Tek seviye sonucu; `selected` bir sonraki seviyede bölünecek yüzler.
struct Level {
    mesh: TriMesh,
    upsample: Upsample,
    face_parent: Vec<u32>,
    selected: Vec<bool>,
}

/// `face_mask` ile seçili yüzleri `levels` kez alt böler.
///
/// Seçili yüzler 1→4 bölünür; seçili bölgeye komşu seçilmemiş yüzler, bölünmüş
/// kenar sayısına göre 1→2 / 1→3 (3 ise 1→4) geçiş üçgenlemesiyle bölünür; T-birleşimi
/// oluşmaz. Kapalı girdi kapalı kalır; açık meshte bölünen sınır kenarı ikiye
/// ayrılır (sınır döngüsü uzar, yeni delik oluşmaz). `levels > 1` için her
/// seviyede yalnız önceki seviyedeki seçili yüzlerin 1→4 çocukları bölünür ve
/// [`Upsample`] matrisleri bileşitilir. `levels == 0` veya tamamen `false`
/// maske: mesh aynı, upsample birim.
///
/// `uvs` aynı ağırlıklarla enterpole edilir; `normals` varsa yeniden hesaplanır.
/// `face_mask` uzunluğu yüz sayısına eşit olmalıdır.
pub fn subdivide_region(
    mesh: &TriMesh,
    face_mask: &[bool],
    levels: u32,
    smooth: bool,
) -> Result<Subdivision, MeshError> {
    mesh.validate()?;
    if face_mask.len() != mesh.faces.len() {
        return Err(MeshError::AttributeLength {
            name: "face_mask",
            expected: mesh.faces.len(),
            got: face_mask.len(),
        });
    }

    let mut current = mesh.clone();
    let mut mask = face_mask.to_vec();
    let mut upsample = Upsample::identity(mesh.positions.len());
    let mut parent: Vec<u32> = (0..mesh.faces.len() as u32).collect();

    for _ in 0..levels {
        if !mask.iter().any(|&m| m) {
            break;
        }
        let level = subdivide_once(&current, &mask, smooth);
        upsample = upsample.compose(&level.upsample);
        parent = level
            .face_parent
            .iter()
            .map(|&p| parent[p as usize])
            .collect();
        mask = level.selected;
        current = level.mesh;
    }

    // Konumlar ve uv her zaman orijinalden tek U ile üretilir (tutarlılık).
    let positions = upsample.apply(&mesh.positions);
    let mut out = TriMesh::new(positions, current.faces.clone())?;
    if let Some(uvs) = &mesh.uvs {
        let u: Vec<f64> = uvs.iter().map(|p| p[0]).collect();
        let v: Vec<f64> = uvs.iter().map(|p| p[1]).collect();
        let (u, v) = (upsample.apply_scalar(&u), upsample.apply_scalar(&v));
        out.uvs = Some(u.into_iter().zip(v).map(|(a, b)| [a, b] as Vec2).collect());
    }
    if mesh.normals.is_some() {
        out = out.with_vertex_normals();
    }

    Ok(Subdivision {
        mesh: out,
        upsample,
        face_parent: parent,
    })
}

fn edge_key(a: u32, b: u32) -> [u32; 2] {
    if a < b { [a, b] } else { [b, a] }
}

fn subdivide_once(mesh: &TriMesh, mask: &[bool], smooth: bool) -> Level {
    let n = mesh.positions.len();

    // Kenar -> komşu yüzlerdeki karşı köşeler.
    let mut opposite: BTreeMap<[u32; 2], Vec<u32>> = BTreeMap::new();
    for &[a, b, c] in &mesh.faces {
        opposite.entry(edge_key(a, b)).or_default().push(c);
        opposite.entry(edge_key(b, c)).or_default().push(a);
        opposite.entry(edge_key(c, a)).or_default().push(b);
    }

    let mut marked: BTreeSet<[u32; 2]> = BTreeSet::new();
    for (face, &[a, b, c]) in mesh.faces.iter().enumerate() {
        if mask[face] {
            marked.insert(edge_key(a, b));
            marked.insert(edge_key(b, c));
            marked.insert(edge_key(c, a));
        }
    }

    // Orta nokta köşeleri: sıralı kenar sırasıyla, sona eklenir.
    let mut rows: Vec<Vec<(u32, f64)>> = (0..n as u32).map(|i| vec![(i, 1.0)]).collect();
    let mut mid: BTreeMap<[u32; 2], u32> = BTreeMap::new();
    for &edge in &marked {
        let index = rows.len() as u32;
        let opp = &opposite[&edge];
        let row = if smooth && opp.len() == 2 && opp[0] != opp[1] {
            let mut r = vec![
                (edge[0], 3.0 / 8.0),
                (edge[1], 3.0 / 8.0),
                (opp[0], 1.0 / 8.0),
                (opp[1], 1.0 / 8.0),
            ];
            r.sort_by_key(|&(i, _)| i);
            r
        } else {
            vec![(edge[0], 0.5), (edge[1], 0.5)]
        };
        rows.push(row);
        mid.insert(edge, index);
    }

    // Geçiş üçgenlemesinde köşegen seçimi için yaklaşık (doğrusal) konumlar.
    let pos_of = |i: u32| -> Vec3 {
        let mut out = [0.0; 3];
        for &(s, w) in &rows[i as usize] {
            let p = mesh.positions[s as usize];
            for k in 0..3 {
                out[k] += w * p[k];
            }
        }
        out
    };
    let len2 = |a: u32, b: u32| {
        let d = sub(pos_of(a), pos_of(b));
        d[0] * d[0] + d[1] * d[1] + d[2] * d[2]
    };

    let mut faces: Vec<[u32; 3]> = Vec::new();
    let mut face_parent: Vec<u32> = Vec::new();
    let mut selected: Vec<bool> = Vec::new();
    for (fi, &[a, b, c]) in mesh.faces.iter().enumerate() {
        let m = |x: u32, y: u32| mid.get(&edge_key(x, y)).copied();
        let (mab, mbc, mca) = (m(a, b), m(b, c), m(c, a));
        let count = [mab, mbc, mca].iter().flatten().count();
        let mut push = |t: [u32; 3], sel: bool| {
            faces.push(t);
            face_parent.push(fi as u32);
            selected.push(sel);
        };
        match count {
            0 => push([a, b, c], false),
            3 => {
                let (mab, mbc, mca) = (mab.unwrap(), mbc.unwrap(), mca.unwrap());
                let sel = mask[fi];
                push([a, mab, mca], sel);
                push([b, mbc, mab], sel);
                push([c, mca, mbc], sel);
                push([mab, mbc, mca], sel);
            }
            1 => {
                // (p, q) bölünmüş kenar, r karşı köşe; yön korunur.
                let (p, q, r, mp) = if let Some(x) = mab {
                    (a, b, c, x)
                } else if let Some(x) = mbc {
                    (b, c, a, x)
                } else {
                    (c, a, b, mca.unwrap())
                };
                push([p, mp, r], false);
                push([mp, q, r], false);
            }
            _ => {
                // Bölünmemiş kenar (p, q); r'de buluşan iki kenar bölünmüş.
                let (p, q, r, mqr, mrp) = match (mab, mbc, mca) {
                    (None, Some(x), Some(y)) => (a, b, c, x, y),
                    (Some(x), None, Some(y)) => (b, c, a, y, x),
                    (Some(x), Some(y), None) => (c, a, b, x, y),
                    _ => unreachable!("count == 2"),
                };
                push([mqr, r, mrp], false);
                if len2(p, mqr) <= len2(q, mrp) {
                    push([p, q, mqr], false);
                    push([p, mqr, mrp], false);
                } else {
                    push([p, q, mrp], false);
                    push([q, mqr, mrp], false);
                }
            }
        }
    }

    let upsample = Upsample { n_source: n, rows };
    let positions = upsample.apply(&mesh.positions);
    let mut out = TriMesh {
        positions,
        faces,
        uvs: None,
        normals: None,
    };
    if let Some(uvs) = &mesh.uvs {
        let u: Vec<f64> = uvs.iter().map(|p| p[0]).collect();
        let v: Vec<f64> = uvs.iter().map(|p| p[1]).collect();
        let (u, v) = (upsample.apply_scalar(&u), upsample.apply_scalar(&v));
        out.uvs = Some(u.into_iter().zip(v).map(|(a, b)| [a, b]).collect());
    }

    Level {
        mesh: out,
        upsample,
        face_parent,
        selected,
    }
}
