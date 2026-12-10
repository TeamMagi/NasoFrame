//! Marching cubes (Lorensen–Cline).
//!
//! Üçgenleme tablosu çalışma zamanında, klasik küp numaralandırmasından
//! (köşe 0..8, kenar 0..12) türetilir: her küp yüzündeki kesişim parçaları
//! "içteki köşeler ayrık" kuralıyla (belirsiz yüzlerde de sabit) çiftlenir,
//! parçalar döngülere bağlanır ve her döngü yelpaze üçgenlenir. Yüz kuralı
//! yalnız köşe işaretlerine bağlı olduğundan komşu küpler çatlamaz.

use std::collections::HashMap;
use std::sync::OnceLock;

use naso_mesh::TriMesh;

use crate::recon::tsdf::TsdfVolume;

/// Küp köşelerinin birim küp içindeki ofsetleri.
const CORNERS: [[usize; 3]; 8] = [
    [0, 0, 0],
    [1, 0, 0],
    [1, 1, 0],
    [0, 1, 0],
    [0, 0, 1],
    [1, 0, 1],
    [1, 1, 1],
    [0, 1, 1],
];

/// Kenar → (köşe a, köşe b).
const EDGES: [[usize; 2]; 12] = [
    [0, 1],
    [1, 2],
    [2, 3],
    [3, 0],
    [4, 5],
    [5, 6],
    [6, 7],
    [7, 4],
    [0, 4],
    [1, 5],
    [2, 6],
    [3, 7],
];

/// Yüz köşe döngüleri (yönü çalışma zamanında dışarıdan bakışa göre düzeltilir).
const FACES: [([usize; 4], usize, bool); 6] = [
    ([0, 3, 7, 4], 0, false),
    ([1, 2, 6, 5], 0, true),
    ([0, 1, 5, 4], 1, false),
    ([3, 2, 6, 7], 1, true),
    ([0, 1, 2, 3], 2, false),
    ([4, 5, 6, 7], 2, true),
];

type CaseTable = Vec<Vec<[u8; 3]>>;

fn edge_between(a: usize, b: usize) -> usize {
    EDGES
        .iter()
        .position(|e| (e[0] == a && e[1] == b) || (e[0] == b && e[1] == a))
        .expect("köşeler bir kenarla bağlı olmalı")
}

fn build_table() -> CaseTable {
    // Her yüzün döngüsünü dışarıdan bakışta saat yönü tersi yap.
    let mut cycles: Vec<[usize; 4]> = Vec::new();
    for &(cycle, axis, positive) in &FACES {
        let pt = |c: usize| CORNERS[c].map(|v| v as f64);
        let (p0, p1, p2) = (pt(cycle[0]), pt(cycle[1]), pt(cycle[2]));
        let e1 = [p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]];
        let e2 = [p2[0] - p1[0], p2[1] - p1[1], p2[2] - p1[2]];
        let n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ];
        let outward = if positive { 1.0 } else { -1.0 };
        let mut c = cycle;
        if n[axis] * outward < 0.0 {
            c.reverse();
        }
        cycles.push(c);
    }

    let mut table: CaseTable = Vec::with_capacity(256);
    for case in 0..256usize {
        let inside = |c: usize| case >> c & 1 == 1;
        // next[kenar] = döngüde izleyen kenar.
        let mut next = [usize::MAX; 12];
        for cyc in &cycles {
            for k in 0..4 {
                let (pk, pn) = (cyc[k], cyc[(k + 1) % 4]);
                // Giriş kenarı: dışarıdan içeri geçiş.
                if !inside(pk) && inside(pn) {
                    // Çıkış kenarı: içeride kalındığı sürece ilerle (belirsiz yüzde
                    // bu, içteki köşeyi kesen bitişik kenardır).
                    let mut exit_k = (k + 1) % 4;
                    while inside(cyc[(exit_k + 1) % 4]) {
                        exit_k = (exit_k + 1) % 4;
                    }
                    let e_in = edge_between(pk, pn);
                    let e_out = edge_between(cyc[exit_k], cyc[(exit_k + 1) % 4]);
                    debug_assert_eq!(next[e_in], usize::MAX);
                    next[e_in] = e_out;
                }
            }
        }
        let mut tris: Vec<[u8; 3]> = Vec::new();
        let mut visited = [false; 12];
        for start in 0..12 {
            if visited[start] || next[start] == usize::MAX {
                continue;
            }
            let mut lp = vec![start];
            visited[start] = true;
            let mut cur = next[start];
            while cur != start {
                debug_assert!(next[cur] != usize::MAX && !visited[cur]);
                visited[cur] = true;
                lp.push(cur);
                cur = next[cur];
            }
            for i in 1..lp.len() - 1 {
                tris.push([lp[0] as u8, lp[i] as u8, lp[i + 1] as u8]);
            }
        }
        table.push(tris);
    }
    table
}

fn table() -> &'static CaseTable {
    static TABLE: OnceLock<CaseTable> = OnceLock::new();
    TABLE.get_or_init(build_table)
}

/// `iso` seviyesindeki yüzeyi çıkarır.
///
/// `tsdf < iso` içeri sayılır; yüz normalleri artan değere (boş alan) doğru, yani
/// dışa bakar. Köşelerinden biri hiç gözlenmemiş (ağırlık 0) küpler atlanır.
/// Aynı kenar tek köşe üretir, dolayısıyla bağlantılı kapalı yüzey watertight
/// çıkar. Mesh'te `uvs`/`normals` yoktur.
pub fn extract_mesh(vol: &TsdfVolume, iso: f32) -> TriMesh {
    let table = table();
    let [nx, ny, nz] = vol.dims;
    let mut positions: Vec<[f64; 3]> = Vec::new();
    let mut faces: Vec<[u32; 3]> = Vec::new();
    let mut edge_vertex: HashMap<u64, u32> = HashMap::new();

    if nx < 2 || ny < 2 || nz < 2 {
        return TriMesh {
            positions,
            faces,
            uvs: None,
            normals: None,
        };
    }
    for k in 0..nz - 1 {
        for j in 0..ny - 1 {
            for i in 0..nx - 1 {
                let mut vals = [0.0f32; 8];
                let mut case = 0usize;
                let mut complete = true;
                for (c, off) in CORNERS.iter().enumerate() {
                    match vol.tsdf_at(i + off[0], j + off[1], k + off[2]) {
                        Some(v) => {
                            vals[c] = v;
                            if v < iso {
                                case |= 1 << c;
                            }
                        }
                        None => {
                            complete = false;
                            break;
                        }
                    }
                }
                if !complete || case == 0 || case == 255 {
                    continue;
                }
                for tri in &table[case] {
                    let mut ids = [0u32; 3];
                    for (slot, &e) in ids.iter_mut().zip(tri) {
                        let [ca, cb] = EDGES[e as usize];
                        let (oa, ob) = (CORNERS[ca], CORNERS[cb]);
                        let axis = (0..3).find(|&a| oa[a] != ob[a]).unwrap_or(0);
                        let base = [
                            i + oa[0].min(ob[0]),
                            j + oa[1].min(ob[1]),
                            k + oa[2].min(ob[2]),
                        ];
                        let key = (vol.index(base[0], base[1], base[2]) as u64) * 3 + axis as u64;
                        *slot = *edge_vertex.entry(key).or_insert_with(|| {
                            let pa = vol.position(i + oa[0], j + oa[1], k + oa[2]);
                            let pb = vol.position(i + ob[0], j + ob[1], k + ob[2]);
                            let (va, vb) = (f64::from(vals[ca]), f64::from(vals[cb]));
                            let t = if (vb - va).abs() > 0.0 {
                                ((f64::from(iso) - va) / (vb - va)).clamp(0.0, 1.0)
                            } else {
                                0.5
                            };
                            positions.push([
                                pa[0] + t * (pb[0] - pa[0]),
                                pa[1] + t * (pb[1] - pa[1]),
                                pa[2] + t * (pb[2] - pa[2]),
                            ]);
                            (positions.len() - 1) as u32
                        });
                    }
                    faces.push(ids);
                }
            }
        }
    }
    TriMesh {
        positions,
        faces,
        uvs: None,
        normals: None,
    }
}
