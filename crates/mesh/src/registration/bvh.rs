//! Üçgenler üzerinde AABB BVH ile en yakın nokta sorgusu.

use crate::Vec3;
use crate::mesh::{TriMesh, cross, dot, normalize_or_zero, sub};

/// En yakın nokta sorgusunun sonucu.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ClosestHit {
    /// Mesh yüzeyindeki en yakın nokta.
    pub point: Vec3,
    /// Noktanın bulunduğu yüzün sırası.
    pub face: u32,
    /// Yüzün üç köşesine göre barisentrik koordinatlar (toplam 1).
    pub bary: [f64; 3],
    /// Sorgu noktasına uzaklık.
    pub distance: f64,
    /// Yüzün birim normali (sıfır alanlı yüzde `[0,0,0]`).
    pub normal: Vec3,
}

const LEAF_SIZE: usize = 4;

#[derive(Debug, Clone)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// Yaprak değilse sol/sağ çocuk; yaprakta `start` ve `count` kullanılır.
    left: u32,
    right: u32,
    start: u32,
    count: u32,
}

/// Üçgen mesh için en yakın nokta dizini (orta nokta bölmeli AABB BVH).
#[derive(Debug, Clone)]
pub struct ClosestPointIndex {
    tris: Vec<[Vec3; 3]>,
    order: Vec<u32>,
    nodes: Vec<Node>,
}

impl ClosestPointIndex {
    /// Mesh'in yüzlerinden dizin kurar; mesh sonradan değişirse yeniden kurulmalıdır.
    pub fn new(mesh: &TriMesh) -> Self {
        let tris: Vec<[Vec3; 3]> = mesh
            .faces
            .iter()
            .map(|&[a, b, c]| {
                [
                    mesh.positions[a as usize],
                    mesh.positions[b as usize],
                    mesh.positions[c as usize],
                ]
            })
            .collect();
        let mut index = Self {
            order: (0..tris.len() as u32).collect(),
            nodes: Vec::new(),
            tris,
        };
        if !index.tris.is_empty() {
            let centroids: Vec<Vec3> = index
                .tris
                .iter()
                .map(|t| {
                    [
                        (t[0][0] + t[1][0] + t[2][0]) / 3.0,
                        (t[0][1] + t[1][1] + t[2][1]) / 3.0,
                        (t[0][2] + t[1][2] + t[2][2]) / 3.0,
                    ]
                })
                .collect();
            let n = index.tris.len();
            index.build(0, n, &centroids);
        }
        index
    }

    /// `order[start..end]` aralığı için düğüm kurar, düğüm indeksini döndürür.
    fn build(&mut self, start: usize, end: usize, centroids: &[Vec3]) -> u32 {
        let mut min = [f64::INFINITY; 3];
        let mut max = [f64::NEG_INFINITY; 3];
        let mut cmin = [f64::INFINITY; 3];
        let mut cmax = [f64::NEG_INFINITY; 3];
        for &f in &self.order[start..end] {
            for v in &self.tris[f as usize] {
                for a in 0..3 {
                    min[a] = min[a].min(v[a]);
                    max[a] = max[a].max(v[a]);
                }
            }
            let c = centroids[f as usize];
            for a in 0..3 {
                cmin[a] = cmin[a].min(c[a]);
                cmax[a] = cmax[a].max(c[a]);
            }
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(Node {
            min,
            max,
            left: 0,
            right: 0,
            start: start as u32,
            count: (end - start) as u32,
        });
        if end - start <= LEAF_SIZE {
            return id;
        }
        let mut axis = 0;
        for a in 1..3 {
            if cmax[a] - cmin[a] > cmax[axis] - cmin[axis] {
                axis = a;
            }
        }
        let mid = 0.5 * (cmin[axis] + cmax[axis]);
        // Bölme: orta noktanın altındakiler sola.
        let slice = &mut self.order[start..end];
        let mut i = 0;
        let mut j = slice.len();
        while i < j {
            if centroids[slice[i] as usize][axis] < mid {
                i += 1;
            } else {
                j -= 1;
                slice.swap(i, j);
            }
        }
        let mut split = start + i;
        if split == start || split == end {
            // Tüm centroid'ler aynı tarafta (örn. çakışık): ortadan böl.
            split = start + (end - start) / 2;
        }
        let left = self.build(start, split, centroids);
        let right = self.build(split, end, centroids);
        let node = &mut self.nodes[id as usize];
        node.left = left;
        node.right = right;
        node.count = 0;
        id
    }

    /// `p` noktasına en yakın yüzey noktası; yüzsüz mesh için `None`.
    pub fn closest(&self, p: Vec3) -> Option<ClosestHit> {
        if self.nodes.is_empty() {
            return None;
        }
        let mut best_d2 = f64::INFINITY;
        let mut best: Option<(u32, Vec3, [f64; 3])> = None;
        let mut stack: Vec<u32> = vec![0];
        while let Some(id) = stack.pop() {
            let node = &self.nodes[id as usize];
            if box_dist2(node, p) >= best_d2 && best.is_some() {
                continue;
            }
            if node.count > 0 {
                let s = node.start as usize;
                for &f in &self.order[s..s + node.count as usize] {
                    let t = &self.tris[f as usize];
                    let (q, bary) = closest_on_triangle(p, t[0], t[1], t[2]);
                    let d = sub(p, q);
                    let d2 = dot(d, d);
                    if best.is_none() || d2 < best_d2 {
                        best_d2 = d2;
                        best = Some((f, q, bary));
                    }
                }
            } else {
                let l = box_dist2(&self.nodes[node.left as usize], p);
                let r = box_dist2(&self.nodes[node.right as usize], p);
                // Yakın çocuk en son itilir (önce işlenir).
                if l <= r {
                    stack.push(node.right);
                    stack.push(node.left);
                } else {
                    stack.push(node.left);
                    stack.push(node.right);
                }
            }
        }
        best.map(|(face, point, bary)| {
            let t = &self.tris[face as usize];
            ClosestHit {
                point,
                face,
                bary,
                distance: best_d2.sqrt(),
                normal: normalize_or_zero(cross(sub(t[1], t[0]), sub(t[2], t[0]))),
            }
        })
    }
}

fn box_dist2(node: &Node, p: Vec3) -> f64 {
    let mut d2 = 0.0;
    for a in 0..3 {
        let d = (node.min[a] - p[a]).max(0.0).max(p[a] - node.max[a]);
        d2 += d * d;
    }
    d2
}

/// Üçgen `abc` üzerinde `p`'ye en yakın nokta ve barisentrik koordinatları.
///
/// Ericson, "Real-Time Collision Detection" §5.1.5 bölge tabanlı yöntemi.
pub(crate) fn closest_on_triangle(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> (Vec3, [f64; 3]) {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return (a, [1.0, 0.0, 0.0]);
    }
    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return (b, [0.0, 1.0, 0.0]);
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return (
            [a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2]],
            [1.0 - v, v, 0.0],
        );
    }
    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return (c, [0.0, 0.0, 1.0]);
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return (
            [a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2]],
            [1.0 - w, 0.0, w],
        );
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return (
            [
                b[0] + w * (c[0] - b[0]),
                b[1] + w * (c[1] - b[1]),
                b[2] + w * (c[2] - b[2]),
            ],
            [0.0, 1.0 - w, w],
        );
    }
    let sum = va + vb + vc;
    if sum.abs() < 1e-300 {
        // Dejenere üçgen: köşe a'ya düş.
        return (a, [1.0, 0.0, 0.0]);
    }
    let denom = 1.0 / sum;
    let v = vb * denom;
    let w = vc * denom;
    (
        [
            a[0] + ab[0] * v + ac[0] * w,
            a[1] + ab[1] * v + ac[1] * w,
            a[2] + ab[2] * v + ac[2] * w,
        ],
        [1.0 - v - w, v, w],
    )
}
