//! Burun bölgesi yerel yoğunlaştırma (SER-16).
//!
//! Yoğunlaştırma **doğrusaldır**: yeni köşeler orijinal köşelerin sabit doğrusal
//! birleşimidir, yoğun mesh = `U · v` ([`naso_mesh::Upsample`]). İlk `N` köşe
//! orijinalle aynı sırada ve konumdadır; yeni köşeler sona eklenir. Böylece
//! parametrik model önce orijinal uzayda değerlendirilir, sonra
//! [`DensifiedModel::dense_vertices`] uygulanır; fit ve rig orijinal uzayda kalır.
//!
//! Konum koruma sözleşmesi için bölme doğrusaldır (`smooth = false`): yoğun
//! yüzeyin geometrisi orijinal üçgenlerle aynıdır, bu yüzden ölçüm noktaları
//! aynı konumda kalır. Sözleşme: `docs/contracts/rig/` ve `docs/contracts/topology/`.

mod error;

use std::collections::BTreeMap;

use naso_mesh::{Subdivision, subdivide_region};

use crate::FaceModel;
use crate::rig::{Rig, SurfacePoint, ToolDef};
use crate::topology::{Regions, TopologyFile, template_hash};

pub use error::DensifyError;

/// Yoğunlaştırılmış model: yoğun mesh, bölgeler ve güncellenmiş rig.
#[derive(Debug, Clone)]
pub struct DensifiedModel {
    /// Orijinal şablonun özeti ([`template_hash`]).
    pub base_hash: String,
    /// Yoğun mesh, upsample matrisi ve yüz ebeveynleri.
    pub subdivision: Subdivision,
    /// Bölgeler (yoğun mesh indeksleriyle).
    pub regions: Regions,
    /// Yoğun mesh'e taşınmış rig (`template_hash` yoğun şablonun özeti).
    pub rig: Rig,
}

impl DensifiedModel {
    /// Orijinal (`N`) köşe konumlarından yoğun köşe konumlarını üretir.
    ///
    /// `base_vertices.len()` orijinal köşe sayısına eşit olmalıdır.
    pub fn dense_vertices(&self, base_vertices: &[[f64; 3]]) -> Vec<[f64; 3]> {
        self.subdivision.upsample.apply(base_vertices)
    }
}

/// `nose` bölgesi + 1 halkayı `levels` seviye yoğunlaştırır.
///
/// Rig araç köşeleri/ağırlıkları upsample ağırlıklarıyla enterpole edilir
/// (orijinal köşe ağırlıkları değişmez; ağırlığı > 0 yeni köşeler eklenir),
/// ölçüm noktaları yoğun yüzlere aynı konumda taşınır.
pub fn densify_nose(
    model: &FaceModel,
    topo: &TopologyFile,
    rig: &Rig,
    levels: u32,
) -> Result<DensifiedModel, DensifyError> {
    topo.validate_against(model)?;
    rig.validate_against(model)?;

    let mesh = model.template_mesh();
    let n = mesh.vertex_count();

    let mut regions = Regions {
        vertex_count: n,
        sets: topo.regions.clone(),
    };
    if !regions.sets.contains_key("nose") {
        return Err(DensifyError::MissingRegion("nose".to_owned()));
    }
    regions.grow(&mesh, "nose", 1);
    let face_mask = regions
        .face_mask(&mesh, "nose")
        .ok_or_else(|| DensifyError::MissingRegion("nose".to_owned()))?;

    let subdivision = subdivide_region(&mesh, &face_mask, levels, false)?;
    let upsample = &subdivision.upsample;
    let n_dense = upsample.n_dense();

    // Bölgeler: tüm kaynak köşeleri bölgede olan yeni köşe bölgeye girer.
    let mut dense_sets = BTreeMap::new();
    for (name, set) in &topo.regions {
        let mut member = vec![false; n];
        for &i in set {
            member[i as usize] = true;
        }
        let mut dense: Vec<u32> = set.clone();
        for (d, row) in upsample.rows.iter().enumerate().skip(n) {
            if row.iter().all(|&(s, _)| member[s as usize]) {
                dense.push(d as u32);
            }
        }
        dense_sets.insert(name.clone(), dense);
    }
    let dense_regions = Regions {
        vertex_count: n_dense,
        sets: dense_sets,
    };
    dense_regions.validate()?;

    // Rig.
    let dense_template = upsample.apply(model.template());
    let tools = rig
        .tools
        .iter()
        .map(|tool| densify_tool(tool, upsample.rows.as_slice(), n))
        .collect();

    let mut children: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (face, &parent) in subdivision.face_parent.iter().enumerate() {
        children.entry(parent).or_default().push(face);
    }
    let mut landmarks = BTreeMap::new();
    for (name, point) in &rig.landmarks {
        let moved = relocate(point, model, &subdivision, &children, &dense_template)
            .ok_or_else(|| DensifyError::Landmark { name: name.clone() })?;
        landmarks.insert(name.clone(), moved);
    }

    let dense_rig = Rig {
        schema_version: rig.schema_version,
        template_hash: hash_geometry(&dense_template, &subdivision.mesh.faces),
        landmarks,
        tools,
    };

    Ok(DensifiedModel {
        base_hash: template_hash(model),
        subdivision,
        regions: dense_regions,
        rig: dense_rig,
    })
}

/// Aracı yoğun mesh'e taşır: orijinal köşeler aynen, yeni köşeler enterpole.
fn densify_tool(tool: &ToolDef, rows: &[Vec<(u32, f64)>], n: usize) -> ToolDef {
    let mut weight = vec![0.0_f64; n];
    for (&v, &w) in tool.vertices.iter().zip(&tool.weights) {
        weight[v as usize] = w;
    }
    let mut vertices = tool.vertices.clone();
    let mut weights = tool.weights.clone();
    for (d, row) in rows.iter().enumerate().skip(n) {
        let w: f64 = row.iter().map(|&(s, u)| u * weight[s as usize]).sum();
        if w > 0.0 {
            vertices.push(d as u32);
            weights.push(w.min(1.0));
        }
    }
    ToolDef {
        vertices,
        weights,
        ..tool.clone()
    }
}

/// Ölçüm noktasını, ebeveyn yüzün alt yüzlerinden noktayı içerene taşır.
fn relocate(
    point: &SurfacePoint,
    model: &FaceModel,
    subdivision: &Subdivision,
    children: &BTreeMap<u32, Vec<usize>>,
    dense_template: &[[f64; 3]],
) -> Option<SurfacePoint> {
    let template = model.template();
    let [a, b, c] = model.faces().get(point.face as usize).copied()?;
    let (pa, pb, pc) = (
        template[a as usize],
        template[b as usize],
        template[c as usize],
    );
    let target = [
        point.bary[0] * pa[0] + point.bary[1] * pb[0] + point.bary[2] * pc[0],
        point.bary[0] * pa[1] + point.bary[1] * pb[1] + point.bary[2] * pc[1],
        point.bary[0] * pa[2] + point.bary[1] * pb[2] + point.bary[2] * pc[2],
    ];

    let mut best: Option<(f64, usize, [f64; 3])> = None;
    for &child in children.get(&point.face)? {
        let [x, y, z] = subdivision.mesh.faces[child];
        let bary = barycentric(
            target,
            dense_template[x as usize],
            dense_template[y as usize],
            dense_template[z as usize],
        )?;
        let score = bary[0].min(bary[1]).min(bary[2]);
        if best.is_none_or(|(s, _, _)| score > s) {
            best = Some((score, child, bary));
        }
    }
    let (score, child, mut bary) = best?;
    if score < -1e-9 {
        return None;
    }
    for w in &mut bary {
        *w = w.max(0.0);
    }
    let sum: f64 = bary.iter().sum();
    for w in &mut bary {
        *w /= sum;
    }
    Some(SurfacePoint {
        face: child as u32,
        bary,
        vertices: subdivision.mesh.faces[child],
    })
}

/// `p` noktasının `abc` üçgenindeki barycentric koordinatları (düzleme izdüşüm).
fn barycentric(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> Option<[f64; 3]> {
    let sub = |u: [f64; 3], v: [f64; 3]| [u[0] - v[0], u[1] - v[1], u[2] - v[2]];
    let dot = |u: [f64; 3], v: [f64; 3]| u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    let (v0, v1, v2) = (sub(b, a), sub(c, a), sub(p, a));
    let (d00, d01, d11) = (dot(v0, v0), dot(v0, v1), dot(v1, v1));
    let (d20, d21) = (dot(v2, v0), dot(v2, v1));
    let denom = d00 * d11 - d01 * d01;
    if denom.abs() < 1e-30 {
        return None;
    }
    let v = (d11 * d20 - d01 * d21) / denom;
    let w = (d00 * d21 - d01 * d20) / denom;
    Some([1.0 - v - w, v, w])
}

/// [`template_hash`] ile aynı algoritma (FNV-1a 64), verilen geometri için.
fn hash_geometry(positions: &[[f64; 3]], faces: &[[u32; 3]]) -> String {
    const OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    let mut hash = OFFSET;
    let mut eat = |byte: u8| {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(PRIME);
    };
    for vertex in positions {
        for coordinate in vertex {
            coordinate.to_le_bytes().into_iter().for_each(&mut eat);
        }
    }
    for face in faces {
        for index in face {
            index.to_le_bytes().into_iter().for_each(&mut eat);
        }
    }
    format!("{hash:016x}")
}
