//! Tek iş parçacıklı CPU rasterizer'ı.

use naso_mesh::TriMesh;

use crate::camera::Camera;
use crate::error::RenderError;
use crate::maps::{RenderOptions, RenderOutput};

/// Render arka ucu.
///
/// API bu trait arkasında tutulur; [`CpuRenderer`] ilk uygulamadır, wgpu yolu
/// ileride aynı trait'i uygulayacaktır.
pub trait Renderer {
    /// Mesh'i verilen kameradan görüntüleyip piksel haritalarını üretir.
    ///
    /// Kamera [`Camera::validate`] ile doğrulanır. Near düzleminin arkasında
    /// (veya üstünde) en az bir köşesi olan üçgenler, basitlik için kırpılmadan
    /// tamamen atlanır.
    fn render(
        &self,
        mesh: &TriMesh,
        cam: &Camera,
        opts: &RenderOptions,
    ) -> Result<RenderOutput, RenderError>;
}

/// CPU rasterizer'ı: kenar fonksiyonlu, top-left fill rule'lu, z-buffer'lı.
#[derive(Debug, Clone, Copy, Default)]
pub struct CpuRenderer;

impl Renderer for CpuRenderer {
    fn render(
        &self,
        mesh: &TriMesh,
        cam: &Camera,
        opts: &RenderOptions,
    ) -> Result<RenderOutput, RenderError> {
        cam.validate()?;

        let width = cam.width;
        let height = cam.height;
        let len = width as usize * height as usize;

        let normals_cam = if opts.want_normals {
            let world = match &mesh.normals {
                Some(normals) => normals.clone(),
                None => mesh.compute_vertex_normals(),
            };
            Some(
                world
                    .into_iter()
                    .map(|n| {
                        [
                            dot(cam.rotation[0], n),
                            dot(cam.rotation[1], n),
                            dot(cam.rotation[2], n),
                        ]
                    })
                    .collect::<Vec<[f64; 3]>>(),
            )
        } else {
            None
        };
        let uvs = if opts.want_uv { mesh.uvs.clone() } else { None };

        let mut output = RenderOutput {
            width,
            height,
            depth: vec![f32::INFINITY; len],
            face_id: vec![u32::MAX; len],
            barycentric: vec![[0.0; 3]; len],
            silhouette: vec![0; len],
            normal: normals_cam.as_ref().map(|_| vec![[0.0; 3]; len]),
            uv: uvs.as_ref().map(|_| vec![[0.0; 2]; len]),
        };

        let width_i64 = width as i64;
        let height_i64 = height as i64;

        for (face_index, face) in mesh.faces.iter().enumerate() {
            let mut cam_pos = [[0.0_f64; 3]; 3];
            let mut pixel = [[0.0_f64; 2]; 3];
            let mut usable = true;

            for (k, &vertex) in face.iter().enumerate() {
                let position = cam.world_to_camera(mesh.positions[vertex as usize]);
                // Near düzleminin arkasındaki köşe: üçgeni tamamen atla.
                if !position.iter().all(|v| v.is_finite()) || position[2] <= opts.near {
                    usable = false;
                    break;
                }
                cam_pos[k] = position;
                pixel[k] = [
                    cam.fx * position[0] / position[2] + cam.cx,
                    cam.fy * position[1] / position[2] + cam.cy,
                ];
            }
            if !usable {
                continue;
            }

            let area = cross2(sub2(pixel[1], pixel[0]), sub2(pixel[2], pixel[0]));
            if !area.is_finite() || area == 0.0 {
                continue;
            }
            // Kamera +y aşağı olduğundan ön yüzlerin görüntü uzayı alanı negatiftir.
            if opts.cull_backfaces && area > 0.0 {
                continue;
            }

            let orient = area.signum();
            let top_left = [
                is_top_left(sub2(pixel[2], pixel[1]), orient),
                is_top_left(sub2(pixel[0], pixel[2]), orient),
                is_top_left(sub2(pixel[1], pixel[0]), orient),
            ];
            let inv_z = [
                1.0 / cam_pos[0][2],
                1.0 / cam_pos[1][2],
                1.0 / cam_pos[2][2],
            ];

            let min_x = pixel[0][0].min(pixel[1][0]).min(pixel[2][0]).floor() as i64;
            let max_x = pixel[0][0].max(pixel[1][0]).max(pixel[2][0]).ceil() as i64;
            let min_y = pixel[0][1].min(pixel[1][1]).min(pixel[2][1]).floor() as i64;
            let max_y = pixel[0][1].max(pixel[1][1]).max(pixel[2][1]).ceil() as i64;

            let x_start = min_x.clamp(0, width_i64 - 1);
            let x_end = max_x.clamp(0, width_i64 - 1);
            let y_start = min_y.clamp(0, height_i64 - 1);
            let y_end = max_y.clamp(0, height_i64 - 1);

            for y in y_start..=y_end {
                let py = y as f64 + 0.5;
                for x in x_start..=x_end {
                    let px = x as f64 + 0.5;
                    let p = [px, py];

                    let e0 = edge(pixel[1], pixel[2], p);
                    let e1 = edge(pixel[2], pixel[0], p);
                    let e2 = edge(pixel[0], pixel[1], p);

                    let v0 = orient * e0;
                    let v1 = orient * e1;
                    let v2 = orient * e2;
                    if v0 < 0.0 || v1 < 0.0 || v2 < 0.0 {
                        continue;
                    }
                    if (v0 == 0.0 && !top_left[0])
                        || (v1 == 0.0 && !top_left[1])
                        || (v2 == 0.0 && !top_left[2])
                    {
                        continue;
                    }

                    let la = e0 / area;
                    let lb = e1 / area;
                    let lc = e2 / area;

                    let inv = la * inv_z[0] + lb * inv_z[1] + lc * inv_z[2];
                    let z = 1.0 / inv;
                    let zf = z as f32;

                    let index = y as usize * width as usize + x as usize;
                    // Eşit derinlikte küçük yüz indeksi kazanır: yüzler artan
                    // sırada gezildiği için katı `<` karşılaştırması yeterlidir.
                    if zf < output.depth[index] {
                        output.depth[index] = zf;
                        output.face_id[index] = face_index as u32;
                        // Perspektif-doğru barycentric: λ_i / z_i normalize edilir.
                        output.barycentric[index] = [
                            (la * inv_z[0] / inv) as f32,
                            (lb * inv_z[1] / inv) as f32,
                            (lc * inv_z[2] / inv) as f32,
                        ];
                        output.silhouette[index] = 1;

                        if let (Some(normals), Some(target)) =
                            (normals_cam.as_ref(), output.normal.as_mut())
                        {
                            let n0 = normals[face[0] as usize];
                            let n1 = normals[face[1] as usize];
                            let n2 = normals[face[2] as usize];
                            target[index] = normalize3([
                                z * (la * n0[0] * inv_z[0]
                                    + lb * n1[0] * inv_z[1]
                                    + lc * n2[0] * inv_z[2]),
                                z * (la * n0[1] * inv_z[0]
                                    + lb * n1[1] * inv_z[1]
                                    + lc * n2[1] * inv_z[2]),
                                z * (la * n0[2] * inv_z[0]
                                    + lb * n1[2] * inv_z[1]
                                    + lc * n2[2] * inv_z[2]),
                            ]);
                        }

                        if let (Some(uvs), Some(target)) = (uvs.as_ref(), output.uv.as_mut()) {
                            let t0 = uvs[face[0] as usize];
                            let t1 = uvs[face[1] as usize];
                            let t2 = uvs[face[2] as usize];
                            target[index] = [
                                (z * (la * t0[0] * inv_z[0]
                                    + lb * t1[0] * inv_z[1]
                                    + lc * t2[0] * inv_z[2]))
                                    as f32,
                                (z * (la * t0[1] * inv_z[0]
                                    + lb * t1[1] * inv_z[1]
                                    + lc * t2[1] * inv_z[2]))
                                    as f32,
                            ];
                        }
                    }
                }
            }
        }

        Ok(output)
    }
}

fn sub2(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn cross2(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// `p` noktasının `a → b` kenarına göre işaretli kenar fonksiyonu.
fn edge(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    cross2(sub2(b, a), sub2(p, a))
}

/// Top-left fill kuralı: iç tarafı `s·e > 0` olan kenar, yön `s` ile
/// yönlendirildiğinde yukarı (y aşağı koordinatta `dy < 0`) veya soldan sağa
/// yatay ise sınır pikselini kapsar.
fn is_top_left(direction: [f64; 2], orient: f64) -> bool {
    let dx = orient * direction[0];
    let dy = orient * direction[1];
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}

fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn normalize3(v: [f64; 3]) -> [f32; 3] {
    let n = dot(v, v).sqrt();
    if n.is_finite() && n > 1e-12 {
        [(v[0] / n) as f32, (v[1] / n) as f32, (v[2] / n) as f32]
    } else {
        [0.0; 3]
    }
}
