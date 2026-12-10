//! Füzyon ağı temizleme.
//!
//! Buradaki ağlar şablon DEĞİLDİR: köşe sırası/sayısı korunmaz; kullanılmayan
//! köşeler atılır ve kalanlar yeniden numaralanır.

use std::collections::HashSet;

use naso_mesh::TriMesh;

/// Seçilen yüzlerden kompakt ağ kurar (kullanılmayan köşeler atılır).
fn compact(mesh: &TriMesh, faces: impl Iterator<Item = [u32; 3]>) -> TriMesh {
    let mut remap = vec![u32::MAX; mesh.positions.len()];
    let mut positions = Vec::new();
    let mut out_faces = Vec::new();
    for f in faces {
        let mut g = [0u32; 3];
        for (slot, &v) in g.iter_mut().zip(&f) {
            if remap[v as usize] == u32::MAX {
                remap[v as usize] = positions.len() as u32;
                positions.push(mesh.positions[v as usize]);
            }
            *slot = remap[v as usize];
        }
        out_faces.push(g);
    }
    TriMesh {
        positions,
        faces: out_faces,
        uvs: None,
        normals: None,
    }
}

fn find(parent: &mut [u32], mut x: u32) -> u32 {
    while parent[x as usize] != x {
        parent[x as usize] = parent[parent[x as usize] as usize];
        x = parent[x as usize];
    }
    x
}

/// Köşe paylaşımıyla bağlı bileşenlerden en çok yüzlüsünü döndürür.
///
/// Boş ağ boş döner. Eşitlikte en küçük kök indeksli bileşen seçilir.
pub fn largest_component(mesh: &TriMesh) -> TriMesh {
    let n = mesh.positions.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    for f in &mesh.faces {
        let r0 = find(&mut parent, f[0]);
        for &v in &f[1..] {
            let r = find(&mut parent, v);
            if r != r0 {
                let r0 = find(&mut parent, f[0]);
                let (lo, hi) = (r0.min(r), r0.max(r));
                parent[hi as usize] = lo;
            }
        }
    }
    let mut counts = vec![0usize; n];
    for f in &mesh.faces {
        counts[find(&mut parent, f[0]) as usize] += 1;
    }
    let Some((best, _)) = counts
        .iter()
        .enumerate()
        .max_by_key(|&(i, &c)| (c, std::cmp::Reverse(i)))
        .filter(|&(_, &c)| c > 0)
    else {
        return compact(mesh, std::iter::empty());
    };
    let best = best as u32;
    let faces: Vec<[u32; 3]> = mesh
        .faces
        .iter()
        .copied()
        .filter(|f| find(&mut parent, f[0]) == best)
        .collect();
    compact(mesh, faces.into_iter())
}

/// Tüm köşeleri `[min, max]` kutusunda olan yüzleri tutar.
pub fn crop_to_box(mesh: &TriMesh, min: [f64; 3], max: [f64; 3]) -> TriMesh {
    let inside: Vec<bool> = mesh
        .positions
        .iter()
        .map(|p| (0..3).all(|a| p[a] >= min[a] && p[a] <= max[a]))
        .collect();
    compact(
        mesh,
        mesh.faces
            .iter()
            .copied()
            .filter(|f| f.iter().all(|&v| inside[v as usize])),
    )
}

/// Tekdüze Laplace düzgünleştirme: `p ← p + λ (komşu ortalaması − p)`, `iters` kez.
///
/// Sınır köşeleri (açık kenar üzerindekiler) sabit kalır. Köşe/yüz sırası aynıdır.
pub fn laplacian_smooth(mesh: &TriMesh, iters: usize, lambda: f64) -> TriMesh {
    let neighbors = mesh.vertex_neighbors();
    let mut fixed: HashSet<u32> = HashSet::new();
    for e in mesh.boundary_edges() {
        fixed.insert(e[0]);
        fixed.insert(e[1]);
    }
    let mut cur = mesh.positions.clone();
    let mut next = cur.clone();
    for _ in 0..iters {
        for (v, nb) in neighbors.iter().enumerate() {
            if nb.is_empty() || fixed.contains(&(v as u32)) {
                next[v] = cur[v];
                continue;
            }
            let mut avg = [0.0; 3];
            for &u in nb {
                for a in 0..3 {
                    avg[a] += cur[u as usize][a];
                }
            }
            for a in 0..3 {
                avg[a] /= nb.len() as f64;
                next[v][a] = cur[v][a] + lambda * (avg[a] - cur[v][a]);
            }
        }
        std::mem::swap(&mut cur, &mut next);
    }
    TriMesh {
        positions: cur,
        faces: mesh.faces.clone(),
        uvs: None,
        normals: None,
    }
}
