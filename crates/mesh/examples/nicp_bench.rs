//! NICP başarım ölçümü: ~5k köşeli şablon → ~40k köşeli deforme hedef.
//!
//! Çalıştırma: `cargo run --release -p naso-mesh --example nicp_bench`

use std::collections::HashMap;
use std::f64::consts::PI;
use std::time::Instant;

use naso_mesh::TriMesh;
use naso_mesh::registration::{NicpConfig, NicpLandmark, nicp_with_stats};

fn uv_sphere(rings: usize, segs: usize, radius: f64) -> TriMesh {
    let mut pos = vec![[0.0, 0.0, radius]];
    for r in 1..rings {
        let th = PI * r as f64 / rings as f64;
        for s in 0..segs {
            let ph = 2.0 * PI * s as f64 / segs as f64;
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
    TriMesh::new(pos, faces).expect("geçerli küre")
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
            *cache.entry((a.min(b), a.max(b))).or_insert_with(|| {
                let (pa, pb) = (pos[a as usize], pos[b as usize]);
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
        let l = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
        *p = [p[0] / l * radius, p[1] / l * radius, p[2] / l * radius];
    }
    TriMesh::new(pos, faces).expect("geçerli ikosfer")
}

/// Elipsoit + tümsek ile düzgün olmayan deformasyon.
fn deform(p: [f64; 3]) -> [f64; 3] {
    let r = (p[0] * p[0] + p[1] * p[1] + p[2] * p[2]).sqrt();
    let u = [p[0] / r, p[1] / r, p[2] / r];
    let axis = [0.577350269, 0.577350269, 0.577350269];
    let c = (u[0] * axis[0] + u[1] * axis[1] + u[2] * axis[2]).clamp(-1.0, 1.0);
    let ang = c.acos();
    let bump = 1.0 + 0.12 * (-(ang * ang) / (2.0 * 0.35 * 0.35)).exp();
    [p[0] * 1.12 * bump, p[1] * 0.92 * bump, p[2] * 1.04 * bump]
}

fn main() {
    let template = uv_sphere(51, 100, 0.1);
    let mut target = icosphere(6, 0.1);
    for p in &mut target.positions {
        *p = deform(*p);
    }
    let step = template.vertex_count() / 20;
    let landmarks: Vec<NicpLandmark> = (0..20)
        .map(|k| {
            let v = (k * step + 1) as u32;
            NicpLandmark {
                template_vertex: v,
                target: deform(template.positions[v as usize]),
            }
        })
        .collect();
    println!(
        "şablon: {} köşe / {} yüz; hedef: {} köşe / {} yüz; landmark: {}",
        template.vertex_count(),
        template.face_count(),
        target.vertex_count(),
        target.face_count(),
        landmarks.len()
    );

    let cfg = NicpConfig::default();
    let t = Instant::now();
    let (res, st) = nicp_with_stats(&template, &target, &landmarks, &cfg).expect("nicp");
    let total = t.elapsed().as_secs_f64();

    let n = res.per_vertex_distance.len() as f64;
    let mean = res.per_vertex_distance.iter().sum::<f64>() / n;
    let max = res.per_vertex_distance.iter().cloned().fold(0.0, f64::max);
    println!("toplam            : {total:8.3} s");
    println!("eşleşme araması   : {:8.3} s", st.correspondence_secs);
    println!("matris kurma      : {:8.3} s", st.assembly_secs);
    println!(
        "CG çözümü         : {:8.3} s  ({} çözüm, {} yineleme, ort. {:.1})",
        st.solve_secs,
        st.cg_solves,
        st.cg_iterations,
        st.cg_iterations as f64 / st.cg_solves.max(1) as f64
    );
    println!("dış yineleme      : {}", st.outer_iterations);
    println!(
        "sonuç             : ort. mesafe {mean:.3e}, maks {max:.3e}, rms {:.3e}, inlier {:.4}",
        res.residual_rms, res.inlier_ratio
    );
}
