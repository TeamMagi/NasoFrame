//! Kayıt (BVH, CG, rigid_align, NICP) testleri; yalnız sentetik veri.

#![allow(clippy::needless_range_loop)]

mod common;

use std::collections::HashMap;

use naso_mesh::registration::{
    ClosestPointIndex, Csr, NicpConfig, NicpLandmark, RegistrationError, nicp, rigid_align,
    solve_least_squares, solve_spd,
};
use naso_mesh::{SparseMatrix, TriMesh};

// ---------- yardımcılar ----------

struct Lcg(u64);

impl Lcg {
    fn next(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64) / ((1u64 << 53) as f64)
    }
    fn range(&mut self, lo: f64, hi: f64) -> f64 {
        lo + (hi - lo) * self.next()
    }
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// Brute-force en yakın nokta (Ericson'dan bağımsız: dikme + kenar/köşe adayları, ince örnekleme yok).
fn brute_distance(mesh: &TriMesh, p: [f64; 3]) -> f64 {
    let mut best = f64::INFINITY;
    for f in &mesh.faces {
        let a = mesh.positions[f[0] as usize];
        let b = mesh.positions[f[1] as usize];
        let c = mesh.positions[f[2] as usize];
        best = best.min(tri_dist(p, a, b, c));
    }
    best
}

fn seg_dist(p: [f64; 3], a: [f64; 3], b: [f64; 3]) -> f64 {
    let ab = sub(b, a);
    let t = (dot(sub(p, a), ab) / dot(ab, ab)).clamp(0.0, 1.0);
    let q = [a[0] + t * ab[0], a[1] + t * ab[1], a[2] + t * ab[2]];
    dot(sub(p, q), sub(p, q)).sqrt()
}

fn tri_dist(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> f64 {
    let n = cross(sub(b, a), sub(c, a));
    let nn = dot(n, n);
    // Düzleme dik izdüşüm üçgen içinde mi (barisentrik).
    let ap = sub(p, a);
    let d = dot(ap, n) / nn;
    let q = [p[0] - d * n[0], p[1] - d * n[1], p[2] - d * n[2]];
    let w_a = dot(cross(sub(c, b), sub(q, b)), n) / nn;
    let w_b = dot(cross(sub(a, c), sub(q, c)), n) / nn;
    let w_c = dot(cross(sub(b, a), sub(q, a)), n) / nn;
    if w_a >= 0.0 && w_b >= 0.0 && w_c >= 0.0 {
        return (d * d * nn).sqrt();
    }
    seg_dist(p, a, b)
        .min(seg_dist(p, b, c))
        .min(seg_dist(p, c, a))
}

fn uv_sphere(rings: usize, segs: usize, radius: f64) -> TriMesh {
    let mut pos = vec![[0.0, 0.0, radius]];
    for r in 1..rings {
        let th = std::f64::consts::PI * r as f64 / rings as f64;
        for s in 0..segs {
            let ph = 2.0 * std::f64::consts::PI * s as f64 / segs as f64;
            pos.push([
                radius * th.sin() * ph.cos(),
                radius * th.sin() * ph.sin(),
                radius * th.cos(),
            ]);
        }
    }
    pos.push([0.0, 0.0, -radius]);
    let south = (pos.len() - 1) as u32;
    let ring = |r: usize, s: usize| (1 + (r - 1) * segs + s % segs) as u32;
    let mut faces = Vec::new();
    for s in 0..segs {
        faces.push([0, ring(1, s), ring(1, s + 1)]);
    }
    for r in 1..rings - 1 {
        for s in 0..segs {
            faces.push([ring(r, s), ring(r + 1, s), ring(r + 1, s + 1)]);
            faces.push([ring(r, s), ring(r + 1, s + 1), ring(r, s + 1)]);
        }
    }
    for s in 0..segs {
        faces.push([south, ring(rings - 1, s + 1), ring(rings - 1, s)]);
    }
    TriMesh::new(pos, faces).unwrap()
}

fn icosphere(subdiv: usize, radius: f64) -> TriMesh {
    let t = (1.0 + 5.0_f64.sqrt()) / 2.0;
    let mut pos: Vec<[f64; 3]> = vec![
        [-1.0, t, 0.0],
        [1.0, t, 0.0],
        [-1.0, -t, 0.0],
        [1.0, -t, 0.0],
        [0.0, -1.0, t],
        [0.0, 1.0, t],
        [0.0, -1.0, -t],
        [0.0, 1.0, -t],
        [t, 0.0, -1.0],
        [t, 0.0, 1.0],
        [-t, 0.0, -1.0],
        [-t, 0.0, 1.0],
    ];
    let mut faces: Vec<[u32; 3]> = vec![
        [0, 11, 5],
        [0, 5, 1],
        [0, 1, 7],
        [0, 7, 10],
        [0, 10, 11],
        [1, 5, 9],
        [5, 11, 4],
        [11, 10, 2],
        [10, 7, 6],
        [7, 1, 8],
        [3, 9, 4],
        [3, 4, 2],
        [3, 2, 6],
        [3, 6, 8],
        [3, 8, 9],
        [4, 9, 5],
        [2, 4, 11],
        [6, 2, 10],
        [8, 6, 7],
        [9, 8, 1],
    ];
    for _ in 0..subdiv {
        let mut cache: HashMap<(u32, u32), u32> = HashMap::new();
        let mut next = Vec::new();
        let mut mid = |a: u32, b: u32, pos: &mut Vec<[f64; 3]>| -> u32 {
            let key = (a.min(b), a.max(b));
            *cache.entry(key).or_insert_with(|| {
                let pa = pos[a as usize];
                let pb = pos[b as usize];
                pos.push([
                    (pa[0] + pb[0]) / 2.0,
                    (pa[1] + pb[1]) / 2.0,
                    (pa[2] + pb[2]) / 2.0,
                ]);
                (pos.len() - 1) as u32
            })
        };
        for f in &faces {
            let ab = mid(f[0], f[1], &mut pos);
            let bc = mid(f[1], f[2], &mut pos);
            let ca = mid(f[2], f[0], &mut pos);
            next.push([f[0], ab, ca]);
            next.push([f[1], bc, ab]);
            next.push([f[2], ca, bc]);
            next.push([ab, bc, ca]);
        }
        faces = next;
    }
    for p in &mut pos {
        let l = dot(*p, *p).sqrt();
        *p = [p[0] / l * radius, p[1] / l * radius, p[2] / l * radius];
    }
    TriMesh::new(pos, faces).unwrap()
}

/// Elipsoit + tümsek ile düzgün olmayan deformasyon.
fn deform(p: [f64; 3]) -> [f64; 3] {
    let r = dot(p, p).sqrt();
    let u = [p[0] / r, p[1] / r, p[2] / r];
    let axis = [0.577350269, 0.577350269, 0.577350269];
    let ang = dot(u, axis).clamp(-1.0, 1.0).acos();
    let bump = 1.0 + 0.12 * (-(ang * ang) / (2.0 * 0.35 * 0.35)).exp();
    [p[0] * 1.12 * bump, p[1] * 0.92 * bump, p[2] * 1.04 * bump]
}

fn mean(v: &[f64]) -> f64 {
    v.iter().sum::<f64>() / v.len() as f64
}

/// Yüz normali yönü korunan yüz oranı.
fn orientation_kept(before: &TriMesh, after_positions: &[[f64; 3]]) -> f64 {
    let after = TriMesh::new(after_positions.to_vec(), before.faces.clone()).unwrap();
    let nb = before.face_normals();
    let na = after.face_normals();
    let ok = nb
        .iter()
        .zip(&na)
        .filter(|(a, b)| dot(**a, **b) > 0.0)
        .count();
    ok as f64 / nb.len() as f64
}

// ---------- BVH ----------

fn check_bvh_vs_brute(mesh: &TriMesh, seed: u64) {
    let index = ClosestPointIndex::new(mesh);
    let mut rng = Lcg(seed);
    for _ in 0..500 {
        let p = [
            rng.range(-0.3, 0.3),
            rng.range(-0.3, 0.3),
            rng.range(-0.3, 0.3),
        ];
        let hit = index.closest(p).unwrap();
        let expected = brute_distance(mesh, p);
        assert!(
            (hit.distance - expected).abs() < 1e-12,
            "bvh {} brute {expected}",
            hit.distance
        );
        let d = sub(p, hit.point);
        assert!((dot(d, d).sqrt() - hit.distance).abs() < 1e-12);
        let sum: f64 = hit.bary.iter().sum();
        assert!((sum - 1.0).abs() < 1e-12);
    }
}

#[test]
fn bvh_matches_brute_force_on_grid() {
    let mut mesh = common::grid_5x5();
    for p in &mut mesh.positions {
        *p = [
            p[0] * 0.05 - 0.1,
            p[1] * 0.05 - 0.1,
            (p[0] * p[1]).sin() * 0.01,
        ];
    }
    check_bvh_vs_brute(&mesh, 1);
}

#[test]
fn bvh_matches_brute_force_on_spheres() {
    check_bvh_vs_brute(&uv_sphere(12, 24, 0.1), 2);
    check_bvh_vs_brute(&icosphere(3, 0.1), 3);
}

#[test]
fn bvh_empty_mesh_returns_none() {
    let mesh = TriMesh {
        positions: vec![],
        faces: vec![],
        uvs: None,
        normals: None,
    };
    assert!(ClosestPointIndex::new(&mesh).closest([0.0; 3]).is_none());
}

#[test]
fn closest_point_on_triangle_regions() {
    let index = ClosestPointIndex::new(&common::single_triangle());
    let near = |p: [f64; 3], q: [f64; 3]| {
        let h = index.closest(p).unwrap();
        for a in 0..3 {
            assert!(
                (h.point[a] - q[a]).abs() < 1e-12,
                "{:?} != {:?}",
                h.point,
                q
            );
        }
        h
    };
    // Köşe bölgeleri.
    let h = near([-1.0, -1.0, 0.5], [0.0, 0.0, 0.0]);
    assert_eq!(h.bary, [1.0, 0.0, 0.0]);
    near([2.0, -1.0, 0.0], [1.0, 0.0, 0.0]);
    near([-1.0, 2.0, 0.0], [0.0, 1.0, 0.0]);
    // Kenar bölgeleri.
    near([0.5, -1.0, 0.3], [0.5, 0.0, 0.0]);
    near([-1.0, 0.5, 0.0], [0.0, 0.5, 0.0]);
    let h = near([1.0, 1.0, 0.0], [0.5, 0.5, 0.0]);
    assert!((h.bary[1] - 0.5).abs() < 1e-12 && h.bary[0].abs() < 1e-12);
    // İç bölge.
    let h = near([0.25, 0.25, 2.0], [0.25, 0.25, 0.0]);
    assert!((h.distance - 2.0).abs() < 1e-12);
    assert!((h.bary[0] - 0.5).abs() < 1e-12);
    assert_eq!(h.normal, [0.0, 0.0, 1.0]);
    assert_eq!(h.face, 0);
}

// ---------- CG ----------

fn dense_solve(mut a: Vec<Vec<f64>>, mut b: Vec<f64>) -> Vec<f64> {
    let n = b.len();
    for i in 0..n {
        let piv = (i..n)
            .max_by(|&x, &y| a[x][i].abs().partial_cmp(&a[y][i].abs()).unwrap())
            .unwrap();
        a.swap(i, piv);
        b.swap(i, piv);
        for r in i + 1..n {
            let f = a[r][i] / a[i][i];
            for c in i..n {
                a[r][c] -= f * a[i][c];
            }
            b[r] -= f * b[i];
        }
    }
    let mut x = vec![0.0; n];
    for i in (0..n).rev() {
        let mut s = b[i];
        for c in i + 1..n {
            s -= a[i][c] * x[c];
        }
        x[i] = s / a[i][i];
    }
    x
}

#[test]
fn cg_matches_dense_solution() {
    let n = 8;
    let mut rng = Lcg(7);
    // SPD: B Bᵀ + n I
    let bm: Vec<Vec<f64>> = (0..n)
        .map(|_| (0..n).map(|_| rng.range(-1.0, 1.0)).collect())
        .collect();
    let mut dense = vec![vec![0.0; n]; n];
    for i in 0..n {
        for j in 0..n {
            for k in 0..n {
                dense[i][j] += bm[i][k] * bm[j][k];
            }
            if i == j {
                dense[i][j] += n as f64;
            }
        }
    }
    let mut triplets = Vec::new();
    for i in 0..n {
        for j in 0..n {
            // Tekrarları toplamayı da sına: değeri ikiye böl.
            triplets.push((i as u32, j as u32, dense[i][j] / 2.0));
            triplets.push((i as u32, j as u32, dense[i][j] / 2.0));
        }
    }
    let sparse = SparseMatrix { n, triplets };
    let csr = Csr::from_sparse(&sparse);
    assert_eq!(csr.nnz(), n * n);
    let rhs: Vec<f64> = (0..n).map(|_| rng.range(-1.0, 1.0)).collect();
    let expected = dense_solve(dense.clone(), rhs.clone());
    let mut x = vec![0.0; n];
    let rep = solve_spd(&csr, &rhs, &mut x, 1e-12, 200);
    assert!(rep.converged);
    for i in 0..n {
        assert!((x[i] - expected[i]).abs() < 1e-9);
    }
    // Isıl başlangıç: çözümden başlayınca 0 yineleme.
    let rep = solve_spd(&csr, &rhs, &mut x, 1e-10, 200);
    assert_eq!(rep.iterations, 0);
}

#[test]
fn least_squares_matches_normal_equations() {
    let (m, n) = (12, 5);
    let mut rng = Lcg(11);
    let a: Vec<Vec<f64>> = (0..m)
        .map(|_| (0..n).map(|_| rng.range(-1.0, 1.0)).collect())
        .collect();
    let b: Vec<f64> = (0..m).map(|_| rng.range(-1.0, 1.0)).collect();
    let mut trip = Vec::new();
    for (i, row) in a.iter().enumerate() {
        for (j, &v) in row.iter().enumerate() {
            trip.push((i as u32, j as u32, v));
        }
    }
    let csr = Csr::from_triplets(m, n, &trip);
    let mut ata = vec![vec![0.0; n]; n];
    let mut atb = vec![0.0; n];
    for i in 0..m {
        for j in 0..n {
            atb[j] += a[i][j] * b[i];
            for k in 0..n {
                ata[j][k] += a[i][j] * a[i][k];
            }
        }
    }
    let expected = dense_solve(ata, atb);
    let mut x = vec![0.0; n];
    let rep = solve_least_squares(&csr, &b, &mut x, 1e-12, 200);
    assert!(rep.converged);
    for j in 0..n {
        assert!((x[j] - expected[j]).abs() < 1e-9);
    }
}

// ---------- rigid_align ----------

fn rot_z_x(a: f64, b: f64) -> [[f64; 3]; 3] {
    let (ca, sa, cb, sb) = (a.cos(), a.sin(), b.cos(), b.sin());
    let rz = [[ca, -sa, 0.0], [sa, ca, 0.0], [0.0, 0.0, 1.0]];
    let rx = [[1.0, 0.0, 0.0], [0.0, cb, -sb], [0.0, sb, cb]];
    let mut r = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            for k in 0..3 {
                r[i][j] += rz[i][k] * rx[k][j];
            }
        }
    }
    r
}

fn apply(r: &[[f64; 3]; 3], t: [f64; 3], s: f64, p: [f64; 3]) -> [f64; 3] {
    let mut o = [0.0; 3];
    for i in 0..3 {
        o[i] = s * dot(r[i], p) + t[i];
    }
    o
}

fn det(r: &[[f64; 3]; 3]) -> f64 {
    dot(r[0], cross(r[1], r[2]))
}

#[test]
fn rigid_align_recovers_known_transform() {
    let mut rng = Lcg(5);
    let src: Vec<[f64; 3]> = (0..20)
        .map(|_| {
            [
                rng.range(-1.0, 1.0),
                rng.range(-0.5, 0.5),
                rng.range(-0.2, 0.2),
            ]
        })
        .collect();
    let r = rot_z_x(0.7, -1.1);
    let t = [0.3, -0.2, 0.9];
    let s = 1.7;
    let tgt: Vec<[f64; 3]> = src.iter().map(|&p| apply(&r, t, s, p)).collect();
    let (rr, tt, ss) = rigid_align(&src, &tgt, true);
    assert!((ss - s).abs() < 1e-9);
    for i in 0..3 {
        assert!((tt[i] - t[i]).abs() < 1e-9);
        for j in 0..3 {
            assert!((rr[i][j] - r[i][j]).abs() < 1e-9);
        }
    }
    // Ölçeksiz mod: s = 1, saf rigid veride R,t bulunur.
    let tgt2: Vec<[f64; 3]> = src.iter().map(|&p| apply(&r, t, 1.0, p)).collect();
    let (rr, tt, ss) = rigid_align(&src, &tgt2, false);
    assert_eq!(ss, 1.0);
    for i in 0..3 {
        assert!((tt[i] - t[i]).abs() < 1e-9);
        for j in 0..3 {
            assert!((rr[i][j] - r[i][j]).abs() < 1e-9);
        }
    }
}

#[test]
fn rigid_align_never_reflects() {
    let mut rng = Lcg(9);
    let src: Vec<[f64; 3]> = (0..15)
        .map(|_| {
            [
                rng.range(-1.0, 1.0),
                rng.range(-1.0, 1.0),
                rng.range(-1.0, 1.0),
            ]
        })
        .collect();
    let tgt: Vec<[f64; 3]> = src.iter().map(|p| [-p[0], p[1], p[2]]).collect();
    let (r, _, _) = rigid_align(&src, &tgt, true);
    assert!((det(&r) - 1.0).abs() < 1e-9);
    // Dejenere (3 nokta, düzlemsel) durum da det=+1.
    let (r, _, _) = rigid_align(&src[..3], &tgt[..3], false);
    assert!((det(&r) - 1.0).abs() < 1e-9);
}

// ---------- NICP ----------

#[test]
fn nicp_rigid_case_with_landmarks() {
    let mut template = icosphere(2, 0.1);
    for p in &mut template.positions {
        *p = deform(*p);
    }
    let r = rot_z_x(0.5, 0.3);
    let t = [0.02, -0.01, 0.03];
    let target = TriMesh::new(
        template
            .positions
            .iter()
            .map(|&p| apply(&r, t, 1.0, p))
            .collect(),
        template.faces.clone(),
    )
    .unwrap();
    let landmarks: Vec<NicpLandmark> = [0u32, 17, 50, 100]
        .iter()
        .map(|&v| NicpLandmark {
            template_vertex: v,
            target: target.positions[v as usize],
        })
        .collect();
    let res = nicp(&template, &target, &landmarks, &NicpConfig::default()).unwrap();
    let m = mean(&res.per_vertex_distance);
    println!("rigid: mean distance {m:e}, rms {:e}", res.residual_rms);
    assert!(m < 1e-4, "ortalama mesafe {m}");
    assert_eq!(res.vertices.len(), template.vertex_count());
    assert!(res.inlier_ratio > 0.99);
}

#[test]
fn nicp_different_topology_deformed_sphere() {
    let template = uv_sphere(13, 24, 0.1);
    assert!(template.vertex_count() > 250 && template.vertex_count() < 350);
    let mut target = icosphere(4, 0.1);
    for p in &mut target.positions {
        *p = deform(*p);
    }
    assert_ne!(template.vertex_count(), target.vertex_count());

    let index = ClosestPointIndex::new(&target);
    let before: Vec<f64> = template
        .positions
        .iter()
        .map(|&p| index.closest(p).unwrap().distance)
        .collect();

    let res = nicp(&template, &target, &[], &NicpConfig::default()).unwrap();
    let after = &res.per_vertex_distance;
    let (mb, ma) = (mean(&before), mean(after));
    let max_after = after.iter().cloned().fold(0.0, f64::max);
    let kept = orientation_kept(&template, &res.vertices);
    println!(
        "sphere: before mean {mb:e}, after mean {ma:e}, max {max_after:e}, rms {:e}, inliers {}, kept {kept}",
        res.residual_rms, res.inlier_ratio
    );
    assert_eq!(res.vertices.len(), template.vertex_count());
    assert!(ma < 0.25 * mb, "önce {mb}, sonra {ma}");
    assert!(ma < 1e-3, "ortalama mesafe {ma}");
    assert!(kept >= 0.99, "yönü korunan oran {kept}");
    // Mutlak mesafe, bağımsız hesapla da doğrula.
    let check: Vec<f64> = res
        .vertices
        .iter()
        .map(|&p| brute_distance(&target, p))
        .collect();
    assert!((mean(&check) - ma).abs() < 1e-9);
}

#[test]
fn nicp_boundary_rejection_on_target_with_hole() {
    let template = uv_sphere(13, 24, 0.1);
    let mut full = icosphere(4, 0.1);
    for p in &mut full.positions {
        *p = deform(*p);
    }
    let cap = |f: &[u32; 3]| {
        let c: f64 = f
            .iter()
            .map(|&i| full.positions[i as usize][2])
            .sum::<f64>()
            / 3.0;
        c > 0.06
    };
    let faces: Vec<[u32; 3]> = full.faces.iter().filter(|f| !cap(f)).cloned().collect();
    assert!(faces.len() < full.faces.len());
    let target = TriMesh::new(full.positions.clone(), faces).unwrap();
    assert!(!target.boundary_edges().is_empty());

    let res = nicp(&template, &target, &[], &NicpConfig::default()).unwrap();
    let kept = orientation_kept(&template, &res.vertices);
    println!(
        "hole: inlier_ratio {}, rms {:e}, kept {kept}",
        res.inlier_ratio, res.residual_rms
    );
    assert!(res.inlier_ratio < 1.0, "inlier {}", res.inlier_ratio);
    assert!(res.inlier_ratio > 0.5);
    assert!(kept >= 0.99, "yönü korunan oran {kept}");
    // Reddi kapatınca daha çok inlier olmalı.
    let cfg = NicpConfig {
        reject_boundary: false,
        ..NicpConfig::default()
    };
    let open = nicp(&template, &target, &[], &cfg).unwrap();
    assert!(open.inlier_ratio >= res.inlier_ratio);
}

#[test]
fn nicp_rejects_bad_input() {
    let template = icosphere(1, 0.1);
    let target = icosphere(2, 0.1);
    let empty = TriMesh {
        positions: vec![],
        faces: vec![],
        uvs: None,
        normals: None,
    };
    let cfg = NicpConfig::default();
    assert_eq!(
        nicp(&template, &empty, &[], &cfg).unwrap_err(),
        RegistrationError::EmptyTarget
    );
    let bad_lm = [NicpLandmark {
        template_vertex: 10_000,
        target: [0.0; 3],
    }];
    assert!(matches!(
        nicp(&template, &target, &bad_lm, &cfg).unwrap_err(),
        RegistrationError::LandmarkOutOfRange { index: 10_000, .. }
    ));
    let no_stiff = NicpConfig {
        stiffness: vec![],
        ..NicpConfig::default()
    };
    assert_eq!(
        nicp(&template, &target, &[], &no_stiff).unwrap_err(),
        RegistrationError::EmptyStiffness
    );
}
