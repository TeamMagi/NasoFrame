//! GPU arka ucu ile CPU arka ucu arasında parite testleri.
//!
//! GPU yoksa (adapter bulunamazsa) testler başarısız olmaz; mesaj yazıp
//! erken döner.

#![cfg(feature = "gpu")]

mod common;

use std::sync::OnceLock;

use common::{cube, direct_camera, square, uv_square};
use naso_mesh::TriMesh;
use naso_render::{
    Camera, CpuRenderer, GpuRenderer, RenderOptions, RenderOutput, Renderer, best_renderer,
};

const PI: f64 = std::f64::consts::PI;

/// Süreç içinde tek GPU örneği; adapter yoksa `None`.
fn gpu() -> Option<&'static GpuRenderer> {
    static GPU: OnceLock<Option<GpuRenderer>> = OnceLock::new();
    GPU.get_or_init(|| match GpuRenderer::new() {
        Ok(Some(renderer)) => {
            eprintln!("GPU adapter: {}", renderer.adapter_name());
            Some(renderer)
        }
        Ok(None) => {
            eprintln!("GPU yok, atlandı");
            None
        }
        Err(error) => {
            eprintln!("GPU başlatılamadı ({error}), atlandı");
            None
        }
    })
    .as_ref()
}

fn tilted_plane() -> TriMesh {
    // Kenar kuralı farklarını ölçmek için bilinçli olarak piksel merkezlerine
    // tam oturmayan hafif eğik bir üçgen.
    TriMesh::new(
        vec![[-2.0, -2.0, 2.0], [2.0, -1.85, 2.5], [-1.9, 2.0, 3.0]],
        vec![[0, 1, 2]],
    )
    .expect("eğik düzlem geçerli")
}

fn two_planes() -> TriMesh {
    let positions = vec![
        [-0.75, -0.75, 3.0],
        [0.75, -0.75, 3.0],
        [0.75, 0.75, 3.0],
        [-0.75, 0.75, 3.0],
        [-0.5, -0.5, 2.0],
        [0.5, -0.5, 2.0],
        [0.5, 0.5, 2.0],
        [-0.5, 0.5, 2.0],
    ];
    let faces = vec![[0, 2, 1], [0, 3, 2], [4, 6, 5], [4, 7, 6]];
    TriMesh::new(positions, faces).expect("iki düzlem geçerli")
}

#[derive(Debug, Default)]
struct Parity {
    union: usize,
    silhouette_mismatch: usize,
    common: usize,
    face_match: usize,
    max_depth_diff: f32,
    max_normal_angle_deg: f32,
    max_uv_diff: f32,
}

fn normalize3(value: [f32; 3]) -> f32 {
    (value[0] * value[0] + value[1] * value[1] + value[2] * value[2]).sqrt()
}

fn compare_cpu_gpu(
    gpu: &GpuRenderer,
    mesh: &TriMesh,
    cam: &Camera,
    opts: &RenderOptions,
) -> (RenderOutput, RenderOutput) {
    let cpu = CpuRenderer
        .render(mesh, cam, opts)
        .expect("CPU render başarılı");
    let gpu_out = gpu.render(mesh, cam, opts).expect("GPU render başarılı");
    assert_eq!(cpu.width, gpu_out.width);
    assert_eq!(cpu.height, gpu_out.height);
    (cpu, gpu_out)
}

fn measure(cpu: &RenderOutput, gpu: &RenderOutput) -> Parity {
    let mut parity = Parity::default();

    for (index, &cpu_face) in cpu.face_id.iter().enumerate() {
        let gpu_face = gpu.face_id[index];
        let cpu_visible = cpu_face != u32::MAX;
        let gpu_visible = gpu_face != u32::MAX;

        if cpu_visible != gpu_visible {
            parity.silhouette_mismatch += 1;
        }
        if !(cpu_visible || gpu_visible) {
            continue;
        }
        parity.union += 1;
        if !(cpu_visible && gpu_visible) {
            continue;
        }

        parity.common += 1;
        if cpu_face == gpu_face {
            parity.face_match += 1;
        }

        let depth_diff = (cpu.depth[index] - gpu.depth[index]).abs();
        parity.max_depth_diff = parity.max_depth_diff.max(depth_diff);

        if let (Some(cpu_normals), Some(gpu_normals)) = (&cpu.normal, &gpu.normal) {
            let a = cpu_normals[index];
            let b = gpu_normals[index];
            let (length_a, length_b) = (normalize3(a), normalize3(b));
            if length_a > 1e-6 && length_b > 1e-6 {
                let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (length_a * length_b);
                let angle = dot.clamp(-1.0, 1.0).acos().to_degrees();
                parity.max_normal_angle_deg = parity.max_normal_angle_deg.max(angle);
            }
        }

        if let (Some(cpu_uv), Some(gpu_uv)) = (&cpu.uv, &gpu.uv) {
            let du = (cpu_uv[index][0] - gpu_uv[index][0]).abs();
            let dv = (cpu_uv[index][1] - gpu_uv[index][1]).abs();
            parity.max_uv_diff = parity.max_uv_diff.max(du).max(dv);
        }
    }

    parity
}

fn assert_parity(name: &str, cpu: &RenderOutput, gpu: &RenderOutput) {
    let parity = measure(cpu, gpu);
    assert!(parity.union > 0, "{name}: hiç kapsanan piksel yok");
    assert!(parity.common > 0, "{name}: ortak görünür piksel yok");

    let silhouette_ratio = parity.silhouette_mismatch as f32 / parity.union as f32;
    let face_ratio = parity.face_match as f32 / parity.common as f32;

    eprintln!(
        "{name}: piksel={}/{}, silüet farkı={:.4}%, face_id eşleşmesi={:.3}%, \
         max |Δz|={:.3e} m, max normal açısı={:.4}°, max |Δuv|={:.3e}",
        parity.common,
        parity.union,
        silhouette_ratio * 100.0,
        face_ratio * 100.0,
        parity.max_depth_diff,
        parity.max_normal_angle_deg,
        parity.max_uv_diff,
    );

    assert!(
        silhouette_ratio < 0.005,
        "{name}: silüet farkı {:.4}% < 0,5% olmalı",
        silhouette_ratio * 100.0
    );
    assert!(
        face_ratio >= 0.99,
        "{name}: face_id eşleşmesi {:.3}% >= 99% olmalı",
        face_ratio * 100.0
    );
    assert!(
        parity.max_depth_diff < 1e-4,
        "{name}: derinlik farkı {:.3e} m < 1e-4 olmalı",
        parity.max_depth_diff
    );
    assert!(
        parity.max_normal_angle_deg < 1.0,
        "{name}: normal açı farkı {:.4}° < 1° olmalı",
        parity.max_normal_angle_deg
    );
    assert!(
        parity.max_uv_diff < 1e-3,
        "{name}: uv farkı {:.3e} < 1e-3 olmalı",
        parity.max_uv_diff
    );
}

#[test]
fn cube_matches_cpu() {
    let Some(gpu) = gpu() else {
        return;
    };
    let cam = Camera::look_at(
        [0.0, 0.0, -4.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        PI / 3.0,
        128,
        128,
    );
    let (cpu, gpu_out) = compare_cpu_gpu(gpu, &cube(), &cam, &RenderOptions::default());
    assert_parity("küp", &cpu, &gpu_out);
}

#[test]
fn cube_matches_cpu_with_backface_culling() {
    let Some(gpu) = gpu() else {
        return;
    };
    let cam = Camera::look_at(
        [0.0, 0.0, -4.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        PI / 3.0,
        128,
        128,
    );
    let opts = RenderOptions {
        cull_backfaces: true,
        ..RenderOptions::default()
    };
    let (cpu, gpu_out) = compare_cpu_gpu(gpu, &cube(), &cam, &opts);
    assert_parity("küp (culling)", &cpu, &gpu_out);
}

#[test]
fn tilted_plane_matches_cpu() {
    let Some(gpu) = gpu() else {
        return;
    };
    let cam = direct_camera(20.0, 20.0, 50.0, 50.0, 100, 100);
    let (cpu, gpu_out) = compare_cpu_gpu(gpu, &tilted_plane(), &cam, &RenderOptions::default());
    assert_parity("eğik düzlem", &cpu, &gpu_out);
}

#[test]
fn uv_square_matches_cpu() {
    let Some(gpu) = gpu() else {
        return;
    };
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let (cpu, gpu_out) = compare_cpu_gpu(gpu, &uv_square(2.0), &cam, &RenderOptions::default());
    assert_parity("uv'li kare", &cpu, &gpu_out);
}

#[test]
fn two_planes_match_cpu() {
    let Some(gpu) = gpu() else {
        return;
    };
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let (cpu, gpu_out) = compare_cpu_gpu(gpu, &two_planes(), &cam, &RenderOptions::default());
    assert_parity("iki düzlem", &cpu, &gpu_out);
}

#[test]
fn backface_culling_follows_cpu_orientation() {
    let Some(gpu) = gpu() else {
        return;
    };
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let base = square(2.0);
    // Ters yönlü kare: CPU'ya göre arka yüz.
    let mesh = TriMesh::new(base.positions, vec![[0, 1, 2], [0, 2, 3]]).expect("ters kare geçerli");

    let cull = RenderOptions {
        cull_backfaces: true,
        ..RenderOptions::default()
    };
    let open = RenderOptions {
        cull_backfaces: false,
        ..RenderOptions::default()
    };

    let cpu_cull = CpuRenderer.render(&mesh, &cam, &cull).expect("CPU");
    let gpu_cull = gpu.render(&mesh, &cam, &cull).expect("GPU");
    assert!(cpu_cull.silhouette.iter().all(|&value| value == 0));
    assert!(gpu_cull.silhouette.iter().all(|&value| value == 0));

    let cpu_open = CpuRenderer.render(&mesh, &cam, &open).expect("CPU");
    let gpu_open = gpu.render(&mesh, &cam, &open).expect("GPU");
    assert!(cpu_open.silhouette.contains(&1));
    assert!(gpu_open.silhouette.contains(&1));
    assert_parity("ters kare (culling kapalı)", &cpu_open, &gpu_open);
}

#[test]
fn triangle_behind_near_is_dropped_by_both() {
    let Some(gpu) = gpu() else {
        return;
    };
    let cam = direct_camera(32.0, 32.0, 32.0, 32.0, 64, 64);
    let mesh = TriMesh::new(
        vec![[-1.0, -1.0, 0.0005], [1.0, -1.0, 2.0], [-1.0, 1.0, 2.0]],
        vec![[0, 1, 2]],
    )
    .expect("near kesen üçgen geçerli");

    let opts = RenderOptions::default();
    let cpu = CpuRenderer.render(&mesh, &cam, &opts).expect("CPU");
    let gpu_out = gpu.render(&mesh, &cam, &opts).expect("GPU");
    assert!(cpu.silhouette.iter().all(|&value| value == 0));
    assert!(gpu_out.silhouette.iter().all(|&value| value == 0));
}

#[test]
fn best_renderer_renders_cube() {
    let cam = Camera::look_at(
        [0.0, 0.0, -4.0],
        [0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        PI / 3.0,
        128,
        128,
    );
    let renderer = best_renderer();
    let output = renderer
        .render(&cube(), &cam, &RenderOptions::default())
        .expect("render başarılı");
    let covered = output
        .silhouette
        .iter()
        .filter(|&&value| value == 1)
        .count();
    eprintln!("best_renderer: {covered} piksel kaplandı");
    assert!(covered > 1000, "küp yeterli piksel kaplamalı: {covered}");
    assert!(output.depth.iter().any(|value| value.is_finite()));
}
