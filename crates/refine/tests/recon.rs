//! Derinlik füzyonu + marching cubes + NICP testleri (sentetik veri, CPU).

use std::collections::HashSet;
use std::f64::consts::PI;
use std::time::Instant;

use naso_facemodel::synthetic::tiny_model;
use naso_mesh::TriMesh;
use naso_mesh::registration::{ClosestPointIndex, NicpConfig};
use naso_mesh::subdivide::subdivide_region;
use naso_refine::RefineError;
use naso_refine::recon::{
    ReconConfig, ReconFrame, TsdfVolume, crop_to_box, extract_mesh, laplacian_smooth,
    largest_component, reconstruct_and_register,
};
use naso_render::{Camera, CpuRenderer, RenderOptions, Renderer};

// ---------------------------------------------------------------- yardımcılar

fn uv_sphere(center: [f64; 3], r: f64, nu: usize, nv: usize) -> TriMesh {
    let mut pos = vec![[center[0], center[1] + r, center[2]]];
    for i in 1..nv {
        let th = PI * i as f64 / nv as f64;
        for j in 0..nu {
            let ph = 2.0 * PI * j as f64 / nu as f64;
            pos.push([
                center[0] + r * th.sin() * ph.cos(),
                center[1] + r * th.cos(),
                center[2] + r * th.sin() * ph.sin(),
            ]);
        }
    }
    let south = pos.len() as u32;
    pos.push([center[0], center[1] - r, center[2]]);
    let rv = |i: usize, j: usize| (1 + (i - 1) * nu + j % nu) as u32;
    let mut faces = Vec::new();
    for j in 0..nu {
        faces.push([0, rv(1, j + 1), rv(1, j)]);
    }
    for i in 1..nv - 1 {
        for j in 0..nu {
            faces.push([rv(i, j), rv(i, j + 1), rv(i + 1, j + 1)]);
            faces.push([rv(i, j), rv(i + 1, j + 1), rv(i + 1, j)]);
        }
    }
    for j in 0..nu {
        faces.push([south, rv(nv - 1, j), rv(nv - 1, j + 1)]);
    }
    TriMesh::new(pos, faces).unwrap()
}

/// Birim vektörler: z ekseni etrafında `cos_min ≤ z` başlıklı Fibonacci kümesi.
fn fib_dirs(n: usize, z_min: f64) -> Vec<[f64; 3]> {
    let golden = PI * (3.0 - 5.0_f64.sqrt());
    (0..n)
        .map(|i| {
            let z = 1.0 - (1.0 - z_min) * (i as f64 + 0.5) / n as f64;
            let rho = (1.0 - z * z).sqrt();
            let a = golden * i as f64;
            [rho * a.cos(), rho * a.sin(), z]
        })
        .collect()
}

fn cameras(dirs: &[[f64; 3]], dist: f64, fov: f64, size: u32) -> Vec<Camera> {
    dirs.iter()
        .map(|d| {
            Camera::look_at(
                [d[0] * dist, d[1] * dist, d[2] * dist],
                [0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                fov,
                size,
                size,
            )
        })
        .collect()
}

fn render_depth(mesh: &TriMesh, cam: &Camera) -> Vec<f32> {
    let opts = RenderOptions {
        want_normals: false,
        want_uv: false,
        ..RenderOptions::default()
    };
    CpuRenderer.render(mesh, cam, &opts).unwrap().depth
}

struct Lcg(u64);
impl Lcg {
    fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    fn gauss(&mut self) -> f64 {
        (-2.0 * self.unit().ln()).sqrt() * (2.0 * PI * self.unit()).cos()
    }
}

fn add_noise(depth: &[f32], sigma: f64, rng: &mut Lcg) -> Vec<f32> {
    depth
        .iter()
        .map(|&d| {
            if d.is_finite() {
                d + (sigma * rng.gauss()) as f32
            } else {
                d
            }
        })
        .collect()
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// (ortalama, maks) |‖p−c‖ − r|.
fn sphere_error(mesh: &TriMesh, c: [f64; 3], r: f64) -> (f64, f64) {
    let e: Vec<f64> = mesh
        .positions
        .iter()
        .map(|&p| (dist(p, c) - r).abs())
        .collect();
    (
        e.iter().sum::<f64>() / e.len() as f64,
        e.iter().cloned().fold(0.0, f64::max),
    )
}

fn euler(mesh: &TriMesh) -> i64 {
    mesh.vertex_count() as i64 - mesh.edges().len() as i64 + mesh.face_count() as i64
}

fn fuse(
    cams: &[Camera],
    depths: &[Vec<f32>],
    min: [f64; 3],
    max: [f64; 3],
    vs: f64,
    tr: f64,
) -> TsdfVolume {
    let mut vol = TsdfVolume::new(min, max, vs, tr).unwrap();
    for (c, d) in cams.iter().zip(depths) {
        vol.integrate(c, d, None, 100.0);
    }
    vol
}

/// Normallerin ortalama yönü merkezden dışa mı (yüz başına nokta çarpımı oranı).
fn outward_fraction(mesh: &TriMesh, c: [f64; 3]) -> f64 {
    let n = mesh.face_normals();
    let ok = mesh
        .faces
        .iter()
        .zip(&n)
        .filter(|(f, n)| {
            let p = mesh.positions[f[0] as usize];
            (0..3).map(|a| n[a] * (p[a] - c[a])).sum::<f64>() > 0.0
        })
        .count();
    // Sıfır alanlı (dejenere) yüzlerin normali tanımsızdır; payda dışı.
    let valid = n.iter().filter(|n| n.iter().any(|&x| x != 0.0)).count();
    ok as f64 / valid as f64
}

// ---------------------------------------------------------------- MC birim

#[test]
fn mc_every_single_cube_case_is_consistent() {
    let corners: [[f64; 3]; 8] = [
        [0., 0., 0.],
        [1., 0., 0.],
        [1., 1., 0.],
        [0., 1., 0.],
        [0., 0., 1.],
        [1., 0., 1.],
        [1., 1., 1.],
        [0., 1., 1.],
    ];
    let mut with_faces = 0;
    for case in 0..256usize {
        // tsdf pozitif = dış; bit set = içeride (negatif).
        let mut vals = vec![0.0f32; 8];
        let mut g = [0.0; 3];
        for (c, &o) in corners.iter().enumerate() {
            let inside = case >> c & 1 == 1;
            let v = if inside { -0.5f32 } else { 0.5f32 };
            // Köşe (i,j,k) → i + 2(j + 2k).
            vals[o[0] as usize + 2 * (o[1] as usize + 2 * o[2] as usize)] = v;
            for a in 0..3 {
                g[a] += f64::from(v) * (o[a] - 0.5);
            }
        }
        let vol = TsdfVolume::from_values([0.0; 3], 1.0, [2, 2, 2], 1.0, vals).unwrap();
        let mesh = extract_mesh(&vol, 0.0);
        if case == 0 || case == 255 {
            assert_eq!(mesh.face_count(), 0);
            continue;
        }
        with_faces += 1;
        assert!(mesh.face_count() >= 1, "durum {case}");
        // Yinelenen köşe yok.
        let mut seen = HashSet::new();
        for p in &mesh.positions {
            let key = [0, 1, 2].map(|a| (p[a] * 1e9).round() as i64);
            assert!(seen.insert(key), "durum {case}: tekrarlı köşe");
        }
        // Sınır kenarları küp yüzeyinde; hiçbir kenar ikiden fazla yüz paylaşmaz.
        let mut count = std::collections::HashMap::new();
        for f in &mesh.faces {
            for (a, b) in [(f[0], f[1]), (f[1], f[2]), (f[2], f[0])] {
                *count.entry((a.min(b), a.max(b))).or_insert(0) += 1;
            }
        }
        assert!(count.values().all(|&c| c <= 2), "durum {case}");
        for (&(a, b), &c) in &count {
            if c == 1 {
                let (pa, pb) = (mesh.positions[a as usize], mesh.positions[b as usize]);
                let on_face = (0..3)
                    .any(|ax| (pa[ax] == 0.0 && pb[ax] == 0.0) || (pa[ax] == 1.0 && pb[ax] == 1.0));
                assert!(on_face, "durum {case}: sınır kenarı küp yüzünde değil");
            }
        }
        // Yönelim: toplam alan vektörü artan değer yönünde (dışa).
        let mut area = [0.0; 3];
        for (f, (n, ar)) in mesh
            .faces
            .iter()
            .zip(mesh.face_normals().iter().zip(mesh.face_areas()))
        {
            let _ = f;
            for a in 0..3 {
                area[a] += n[a] * ar;
            }
        }
        let dot: f64 = (0..3).map(|a| area[a] * g[a]).sum();
        assert!(dot > -1e-9, "durum {case}: yön ters ({dot})");
        if case.count_ones() == 1 || case.count_ones() == 7 {
            assert!(dot > 1e-6, "durum {case}: tek köşe yönü");
            if case.count_ones() == 1 {
                assert_eq!(mesh.face_count(), 1);
            }
        }
    }
    assert_eq!(with_faces, 254);
}

#[test]
fn mc_analytic_sphere_grid_is_closed_with_shared_vertices() {
    let n = 24usize;
    let (vs, c, r) = (1.0, 11.6, 7.3);
    let mut vals = vec![0.0f32; n * n * n];
    for k in 0..n {
        for j in 0..n {
            for i in 0..n {
                let d = ((i as f64 - c).powi(2) + (j as f64 - c).powi(2) + (k as f64 - c).powi(2))
                    .sqrt()
                    - r;
                vals[i + n * (j + n * k)] = (d / 3.0).clamp(-1.0, 1.0) as f32;
            }
        }
    }
    let vol = TsdfVolume::from_values([0.0; 3], vs, [n, n, n], 3.0, vals).unwrap();
    let mesh = extract_mesh(&vol, 0.0);
    assert!(mesh.face_count() > 400);
    assert!(mesh.boundary_edges().is_empty());
    assert_eq!(euler(&mesh), 2);
    let mut seen = HashSet::new();
    for p in &mesh.positions {
        assert!(seen.insert([0, 1, 2].map(|a| (p[a] * 1e9).round() as i64)));
    }
    assert_eq!(outward_fraction(&mesh, [c; 3]), 1.0);
    let (mean, max) = sphere_error(&mesh, [c; 3], r);
    println!("analitik küre ızgarası: ort {mean:.4}, maks {max:.4} voxel");
    assert!(max < 0.1);
}

// ---------------------------------------------------------------- füzyon

const R: f64 = 0.04;
const C: [f64; 3] = [0.0, 0.0, 0.0];

fn sphere_scene(n_cams: usize, z_min: f64) -> (Vec<Camera>, Vec<Vec<f32>>) {
    let sphere = uv_sphere(C, R, 96, 48);
    let cams = cameras(&fib_dirs(n_cams, z_min), 0.3, 0.36, 128);
    let depths = cams.iter().map(|c| render_depth(&sphere, c)).collect();
    (cams, depths)
}

#[test]
fn full_view_sphere_fusion_is_accurate_and_closed() {
    let t = Instant::now();
    let (cams, depths) = sphere_scene(16, -1.0);
    let vs = 0.002;
    let vol = fuse(&cams, &depths, [-0.05; 3], [0.05; 3], vs, 0.006);
    let mesh = extract_mesh(&vol, 0.0);
    let (mean, max) = sphere_error(&mesh, C, R);
    println!(
        "tam görüş küre: {} köşe, ort {:.3} mm ({:.3} voxel), maks {:.3} mm ({:.3} voxel), süre {:?}",
        mesh.vertex_count(),
        mean * 1e3,
        mean / vs,
        max * 1e3,
        max / vs,
        t.elapsed()
    );
    assert!(mean < vs / 2.0, "ort {mean}");
    assert!(max < vs, "maks {max}");
    assert!(mesh.boundary_edges().is_empty());
    assert_eq!(euler(&mesh), 2);
    assert_eq!(outward_fraction(&mesh, C), 1.0);
}

#[test]
fn partial_view_gives_open_surface_and_cleanup_works() {
    let (cams, depths) = sphere_scene(10, 0.8);
    let vol = fuse(&cams, &depths, [-0.05; 3], [0.05; 3], 0.002, 0.006);
    let mesh = extract_mesh(&vol, 0.0);
    assert!(!mesh.boundary_edges().is_empty(), "açık yüzey beklenir");
    let (_, max) = sphere_error(&mesh, C, R);
    assert!(max < 0.002, "maks {max}");
    // Hiç gözlenmeyen arka yarıda yüzey yok.
    assert!(mesh.positions.iter().all(|p| p[2] > -0.03));

    // Başıboş üçgen ekle; en büyük bileşen onu atar.
    let n = mesh.vertex_count() as u32;
    let mut with_stray = mesh.clone();
    with_stray
        .positions
        .extend([[0.2, 0.2, 0.2], [0.21, 0.2, 0.2], [0.2, 0.21, 0.2]]);
    with_stray.faces.push([n, n + 1, n + 2]);
    let comp = largest_component(&with_stray);
    // Ham ağda küçük artık parçalar olabilir; başıboş üçgen mutlaka düşer.
    let reference = largest_component(&mesh);
    assert_eq!(comp.face_count(), reference.face_count());
    assert_eq!(comp.vertex_count(), reference.vertex_count());
    assert!(comp.face_count() >= mesh.face_count() - 10);
    assert!(comp.positions.iter().all(|p| p[0] < 0.1));

    // Kırpma: z > 0.02.
    let cropped = crop_to_box(&mesh, [-1.0, -1.0, 0.02], [1.0, 1.0, 1.0]);
    assert!(cropped.face_count() > 0 && cropped.face_count() < mesh.face_count());
    assert!(cropped.positions.iter().all(|p| p[2] >= 0.02));
    cropped.validate().unwrap();

    // Düzgünleştirme: sınır köşeleri sabit, sıra aynı.
    let smooth = laplacian_smooth(&mesh, 3, 0.5);
    assert_eq!(smooth.positions.len(), mesh.positions.len());
    for e in mesh.boundary_edges() {
        for v in e {
            assert_eq!(smooth.positions[v as usize], mesh.positions[v as usize]);
        }
    }
    assert!(smooth.positions != mesh.positions);
}

#[test]
fn fusion_suppresses_depth_noise() {
    let t = Instant::now();
    let sphere = uv_sphere(C, R, 96, 48);
    let cams = cameras(&fib_dirs(16, -1.0), 0.3, 0.36, 128);
    let mut rng = Lcg(7);
    let depths: Vec<Vec<f32>> = cams
        .iter()
        .map(|c| add_noise(&render_depth(&sphere, c), 0.0005, &mut rng))
        .collect();
    let (min, max, vs, tr) = ([-0.05; 3], [0.05; 3], 0.001, 0.004);
    let fused = extract_mesh(&fuse(&cams, &depths, min, max, vs, tr), 0.0);
    let single = extract_mesh(&fuse(&cams[..1], &depths[..1], min, max, vs, tr), 0.0);
    let single = largest_component(&single);
    // Tek karede yalnız görünür kapağın (ön yarı) hatası: kuyruk kenarlarını at.
    let single_front = crop_to_box(&single, [-1.0; 3], [1.0, 1.0, 1.0]);
    let rms = |m: &TriMesh| {
        let s: f64 = m
            .positions
            .iter()
            .map(|&p| (dist(p, C) - R).powi(2))
            .sum::<f64>();
        (s / m.vertex_count() as f64).sqrt()
    };
    let (e_single, e_fused) = (rms(&single_front), rms(&fused));
    println!(
        "gürültü σ=0.5 mm: tek kare RMS {:.3} mm, 16 kare füzyon RMS {:.3} mm, süre {:?}",
        e_single * 1e3,
        e_fused * 1e3,
        t.elapsed()
    );
    assert!(e_fused < e_single, "{e_fused} !< {e_single}");
    assert!(e_fused < 0.0005, "füzyon RMS {e_fused}");
    assert_eq!(euler(&largest_component(&fused)), 2);
}

// ---------------------------------------------------------------- uçtan uca

fn vertex_normals_outward_sign(mesh: &TriMesh) -> f64 {
    let ok = outward_fraction(mesh, [0.0; 3]);
    if ok > 0.5 { 1.0 } else { -1.0 }
}

#[test]
fn end_to_end_registration_beats_template_fit() {
    let t0 = Instant::now();
    let base = tiny_model(42).template_mesh();
    let all = vec![true; base.face_count()];
    let mut template = subdivide_region(&base, &all, 1, false).unwrap().mesh;
    // Şablonu dışa bakar yap (tiny_model sargı yönü içe ise).
    if vertex_normals_outward_sign(&template) < 0.0 {
        for f in &mut template.faces {
            f.swap(1, 2);
        }
    }
    assert!(outward_fraction(&template, [0.0; 3]) > 0.99);

    // "Gerçek kafa": şablon + şekil uzayı dışında düzgün detay (burun 4 mm + 2 mm dalga).
    let normals = template.compute_vertex_normals();
    // Gerçek kafa daha ince örgülüdür (şablonla aynı yüzey, 1 seviye daha bölünmüş).
    let fine = subdivide_region(&template, &vec![true; template.face_count()], 1, false).unwrap();
    let fine_normals = fine.upsample.apply(&normals);
    let nose = *template
        .positions
        .iter()
        .max_by(|a, b| a[2].partial_cmp(&b[2]).unwrap())
        .unwrap();
    let mut truth = fine.mesh.clone();
    for (p, n) in truth.positions.iter_mut().zip(&fine_normals) {
        let bump = 0.004 * (-dist(*p, nose).powi(2) / (2.0 * 0.015_f64.powi(2))).exp();
        let front = ((p[2] - 0.0) / 0.03).clamp(0.0, 1.0);
        let wave = 0.002 * front * (2.0 * PI * p[0] / 0.05).sin() * (2.0 * PI * p[1] / 0.05).cos();
        for a in 0..3 {
            p[a] += (bump + wave) * n[a];
        }
    }

    let cams = cameras(&fib_dirs(15, 0.5), 0.5, 0.6, 192);
    let mut rng = Lcg(11);
    let depths: Vec<Vec<f32>> = cams
        .iter()
        .map(|c| add_noise(&render_depth(&truth, c), 0.0003, &mut rng))
        .collect();
    let frames: Vec<ReconFrame> = cams
        .iter()
        .zip(&depths)
        .map(|(c, d)| ReconFrame {
            camera: c.clone(),
            depth: d,
            confidence: None,
        })
        .collect();
    let cfg = ReconConfig {
        voxel_size: 0.002,
        truncation: 0.008,
        bbox_margin: 0.02,
        smooth_iters: 2,
        nicp: NicpConfig {
            max_distance: Some(0.03),
            ..NicpConfig::default()
        },
    };
    let t1 = Instant::now();
    let res = reconstruct_and_register(&template, &[], &frames, &cfg).unwrap();
    let t_pipe = t1.elapsed();
    assert_eq!(res.registered.len(), template.vertex_count());

    // Değerlendirme: kameralarca gözlenen ön köşeler (şablon normali +z'ye yakın).
    let truth_index = ClosestPointIndex::new(&truth);
    let eval: Vec<usize> = (0..template.vertex_count())
        .filter(|&v| normals[v][2] > 0.5)
        .collect();
    let mean_d = |pts: &[[f64; 3]]| -> f64 {
        eval.iter()
            .map(|&v| truth_index.closest(pts[v]).unwrap().distance)
            .sum::<f64>()
            / eval.len() as f64
    };
    let before = mean_d(&template.positions);
    let after = mean_d(&res.registered);
    let reduction = 1.0 - after / before;

    // Katlanma: yüz normali yönü korunumu.
    let reg_mesh = TriMesh::new(res.registered.clone(), template.faces.clone()).unwrap();
    let (n0, n1) = (template.face_normals(), reg_mesh.face_normals());
    let kept = n0
        .iter()
        .zip(&n1)
        .filter(|(a, b)| (0..3).map(|i| a[i] * b[i]).sum::<f64>() > 0.0)
        .count() as f64
        / n0.len() as f64;
    println!(
        "uçtan uca: ön köşe {} / {}; şablon->gerçek ort {:.3} mm, kayıt sonrası {:.3} mm (azalma {:.1}%); \
         nicp rms {:.3} mm, inlier {:.3}, normal korunumu {:.4}; füzyon ağı {} köşe; boru hattı {:?}, toplam {:?}",
        eval.len(),
        template.vertex_count(),
        before * 1e3,
        after * 1e3,
        reduction * 100.0,
        res.nicp_rms_m * 1e3,
        res.nicp_inlier_ratio,
        kept,
        res.fused.vertex_count(),
        t_pipe,
        t0.elapsed()
    );
    assert!(reduction >= 0.5, "azalma {reduction}");
    assert!(kept >= 0.99, "normal korunumu {kept}");
}

// ---------------------------------------------------------------- hatalar

#[test]
fn invalid_inputs_are_rejected() {
    let template = uv_sphere(C, R, 16, 8);
    let cam = cameras(&[[0.0, 0.0, 1.0]], 0.3, 0.36, 8).remove(0);
    let depth = vec![0.3f32; 64];
    let cfg = ReconConfig {
        voxel_size: 0.005,
        truncation: 0.02,
        ..ReconConfig::default()
    };
    let frame = |d: &'static [f32]| ReconFrame {
        camera: cam.clone(),
        depth: d,
        confidence: None,
    };
    let _ = frame;

    assert!(matches!(
        reconstruct_and_register(&template, &[], &[], &cfg),
        Err(RefineError::NoViews)
    ));
    let short = vec![0.3f32; 10];
    let f = ReconFrame {
        camera: cam.clone(),
        depth: &short,
        confidence: None,
    };
    assert!(matches!(
        reconstruct_and_register(&template, &[], &[f], &cfg),
        Err(RefineError::DepthMapSize { .. })
    ));
    let f = ReconFrame {
        camera: cam.clone(),
        depth: &depth,
        confidence: Some(&short),
    };
    assert!(matches!(
        reconstruct_and_register(&template, &[], &[f], &cfg),
        Err(RefineError::ConfidenceMapSize { .. })
    ));
    // Her yer aynı derinlik, kutuyla kesişmeyen düzlem değil ama yüzey yok → boş.
    let far = vec![f32::INFINITY; 64];
    let f = ReconFrame {
        camera: cam.clone(),
        depth: &far,
        confidence: None,
    };
    assert!(matches!(
        reconstruct_and_register(&template, &[], &[f], &cfg),
        Err(RefineError::EmptyReconstruction)
    ));
    // Aşırı voxel sayısı.
    assert!(TsdfVolume::new([0.0; 3], [1.0; 3], 0.001, 0.004).is_err());
    assert!(TsdfVolume::new([0.0; 3], [1.0; 3], 0.0, 0.004).is_err());
    let big = ReconConfig {
        voxel_size: 1e-4,
        ..cfg
    };
    let f = ReconFrame {
        camera: cam,
        depth: &depth,
        confidence: None,
    };
    assert!(reconstruct_and_register(&template, &[], &[f], &big).is_err());
}
