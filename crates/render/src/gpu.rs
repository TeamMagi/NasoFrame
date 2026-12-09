//! Headless wgpu rasterizer'ı.
//!
//! Pencere veya surface kullanmaz; çıktılar offscreen doku hedeflerine
//! (MRT) render edilir ve CPU'ya geri okunur. [`CpuRenderer`](crate::CpuRenderer)
//! ile aynı [`Renderer`] trait'ini uygular, böylece çağıran taraf arka uçtan
//! bağımsızdır.
//!
//! Her üçgen "unwelded" olarak ayrı köşelerle gönderilir; böylece köşe başına
//! `face_id` ve barycentric köşe kimliği taşınabilir. Near düzleminin
//! arkasında köşesi olan üçgenler CPU yoluyla aynı davranış için listeden
//! çıkarılır.

use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use naso_mesh::TriMesh;

use crate::camera::Camera;
use crate::cpu::Renderer;
use crate::error::RenderError;
use crate::maps::{RenderOptions, RenderOutput};

/// Yüz indeksi hedefi.
const FACE_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Uint;
/// Barycentric hedefi.
const BARY_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Kamera `z` hedefi.
const CAM_Z_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::R32Float;
/// Kamera uzayı normal hedefi.
const NORMAL_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba32Float;
/// Doku koordinatı hedefi.
const UV_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Float;
/// Derinlik hedefi.
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// GPU köşesi: bir üçgenin üç köşesi ayrı ayrı gönderilir.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Vertex {
    /// Dünya koordinatı (metre).
    position: [f32; 3],
    /// Kamera koordinatlı normal (normalize edilmemiş olabilir).
    normal: [f32; 3],
    /// Doku koordinatı.
    uv: [f32; 2],
    /// Üçgenin mesh içindeki yüz indeksi.
    face_id: u32,
    /// Köşe kimliği: `(1,0,0)`, `(0,1,0)` veya `(0,0,1)`.
    bary: [f32; 3],
}

/// Vertex shader uniform bloğu; WGSL tarafındaki [`Uniforms`] ile aynı düzen.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Uniforms {
    r0: [f32; 4],
    r1: [f32; 4],
    r2: [f32; 4],
    t: [f32; 4],
    intrinsics: [f32; 4],
    viewport: [f32; 4],
}

impl Uniforms {
    fn new(cam: &Camera, near: f64, far: f64) -> Self {
        Self {
            r0: [
                cam.rotation[0][0] as f32,
                cam.rotation[0][1] as f32,
                cam.rotation[0][2] as f32,
                0.0,
            ],
            r1: [
                cam.rotation[1][0] as f32,
                cam.rotation[1][1] as f32,
                cam.rotation[1][2] as f32,
                0.0,
            ],
            r2: [
                cam.rotation[2][0] as f32,
                cam.rotation[2][1] as f32,
                cam.rotation[2][2] as f32,
                0.0,
            ],
            t: [
                cam.translation[0] as f32,
                cam.translation[1] as f32,
                cam.translation[2] as f32,
                0.0,
            ],
            intrinsics: [cam.fx as f32, cam.fy as f32, cam.cx as f32, cam.cy as f32],
            viewport: [cam.width as f32, cam.height as f32, near as f32, far as f32],
        }
    }
}

/// Geri okuma için doku kopyası hedefi.
struct Readback {
    buffer: wgpu::Buffer,
    bytes_per_row: u32,
    bytes_per_pixel: u32,
}

/// Headless wgpu rasterizer'ı.
///
/// `new` adapter bulamazsa `Ok(None)` döner; çağıran katman CPU yoluna
/// düşebilir. Aynı örnek yeniden kullanılabilir (her render kendi
/// doku/buffer'larını oluşturur).
#[derive(Debug)]
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline_cull: wgpu::RenderPipeline,
    pipeline_no_cull: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    adapter_name: String,
}

impl GpuRenderer {
    /// Bir GPU adaptörü ve cihazı bulur; yoksa `Ok(None)` döner.
    ///
    /// Adapter isteği başarısız olursa (GPU'suz CI) hata değil `Ok(None)`
    /// döner. Cihaz oluşturma hatası [`RenderError::Gpu`] olarak bildirilir.
    pub fn new() -> Result<Option<Self>, RenderError> {
        let instance = wgpu::Instance::default();
        let Ok(adapter) =
            pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default()))
        else {
            return Ok(None);
        };

        let descriptor = wgpu::DeviceDescriptor {
            label: Some("naso-render-gpu"),
            required_features: wgpu::Features::empty(),
            required_limits: adapter.limits(),
            default_queue: wgpu::QueueDescriptor {
                label: Some("naso-render-queue"),
            },
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::MemoryUsage,
            trace: wgpu::Trace::Off,
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))
            .map_err(|error| RenderError::Gpu(format!("cihaz oluşturulamadı: {error}")))?;

        let adapter_name = adapter.get_info().name;
        let bind_group_layout = create_bind_group_layout(&device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("naso-render-pipeline-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let pipeline_cull = create_pipeline(&device, &pipeline_layout, true);
        let pipeline_no_cull = create_pipeline(&device, &pipeline_layout, false);

        Ok(Some(Self {
            device,
            queue,
            pipeline_cull,
            pipeline_no_cull,
            bind_group_layout,
            adapter_name,
        }))
    }

    /// Seçilen GPU adaptörünün adı (raporlama ve testler için).
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }
}

impl Renderer for GpuRenderer {
    fn render(
        &self,
        mesh: &TriMesh,
        cam: &Camera,
        opts: &RenderOptions,
    ) -> Result<RenderOutput, RenderError> {
        cam.validate()?;

        let width = cam.width;
        let height = cam.height;
        let near = opts.near;
        let far = scene_far(mesh, cam, near);
        let vertices = build_vertices(mesh, cam, opts);

        if vertices.is_empty() {
            return Ok(empty_output(width, height, mesh, opts));
        }

        let vertex_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("naso-render-vertices"),
            size: (vertices.len() * std::mem::size_of::<Vertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&vertices));

        let uniforms = Uniforms::new(cam, near, far);
        let uniform_buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("naso-render-uniforms"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue
            .write_buffer(&uniform_buffer, 0, bytemuck::bytes_of(&uniforms));

        let bind_group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("naso-render-bind-group"),
            layout: &self.bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let targets = create_targets(&self.device, width, height);
        let depth = create_depth(&self.device, width, height);

        let face_readback = make_readback(&self.device, width, height, 4, "face-id");
        let bary_readback = make_readback(&self.device, width, height, 16, "barycentric");
        let cam_z_readback = make_readback(&self.device, width, height, 4, "camera-z");
        let normal_readback = make_readback(&self.device, width, height, 16, "normal");
        let uv_readback = make_readback(&self.device, width, height, 8, "uv");
        let depth_readback = make_readback(&self.device, width, height, 4, "depth");

        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("naso-render-encoder"),
            });

        let clear_face = wgpu::Color {
            r: u32::MAX as f64,
            g: 0.0,
            b: 0.0,
            a: 0.0,
        };
        let clear_zero = wgpu::Color::TRANSPARENT;
        let color_attachments = [
            Some(color_attachment(&targets.face.view, clear_face)),
            Some(color_attachment(&targets.bary.view, clear_zero)),
            Some(color_attachment(&targets.cam_z.view, clear_zero)),
            Some(color_attachment(&targets.normal.view, clear_zero)),
            Some(color_attachment(&targets.uv.view, clear_zero)),
        ];

        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("naso-render-pass"),
                color_attachments: &color_attachments,
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth.view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            let pipeline = if opts.cull_backfaces {
                &self.pipeline_cull
            } else {
                &self.pipeline_no_cull
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind_group, &[]);
            pass.set_vertex_buffer(0, vertex_buffer.slice(..));
            pass.draw(0..vertices.len() as u32, 0..1);
        }

        copy_out(
            &mut encoder,
            &targets.face.texture,
            &face_readback,
            width,
            height,
        );
        copy_out(
            &mut encoder,
            &targets.bary.texture,
            &bary_readback,
            width,
            height,
        );
        copy_out(
            &mut encoder,
            &targets.cam_z.texture,
            &cam_z_readback,
            width,
            height,
        );
        copy_out(
            &mut encoder,
            &targets.normal.texture,
            &normal_readback,
            width,
            height,
        );
        copy_out(
            &mut encoder,
            &targets.uv.texture,
            &uv_readback,
            width,
            height,
        );
        copy_out(&mut encoder, &depth.texture, &depth_readback, width, height);

        self.queue.submit(Some(encoder.finish()));

        let readbacks = [
            read_mapped(self, &face_readback, width, height)?,
            read_mapped(self, &bary_readback, width, height)?,
            read_mapped(self, &cam_z_readback, width, height)?,
            read_mapped(self, &normal_readback, width, height)?,
            read_mapped(self, &uv_readback, width, height)?,
            read_mapped(self, &depth_readback, width, height)?,
        ];

        assemble_output(width, height, mesh, opts, &readbacks)
    }
}

/// Hedef dokuları ve görünümlerini tutar.
struct Targets {
    face: Target,
    bary: Target,
    cam_z: Target,
    normal: Target,
    uv: Target,
}

struct Target {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

fn create_bind_group_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("naso-render-bind-group-layout"),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn create_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    cull_backfaces: bool,
) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("naso-render-shader"),
        source: wgpu::ShaderSource::Wgsl(include_str!("shader.wgsl").into()),
    });

    const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
        0 => Float32x3,
        1 => Float32x3,
        2 => Float32x2,
        3 => Uint32,
        4 => Float32x3
    ];
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &ATTRIBUTES,
    };

    let targets = [
        Some(FACE_FORMAT.into()),
        Some(BARY_FORMAT.into()),
        Some(CAM_Z_FORMAT.into()),
        Some(NORMAL_FORMAT.into()),
        Some(UV_FORMAT.into()),
    ];

    let primitive = wgpu::PrimitiveState {
        topology: wgpu::PrimitiveTopology::TriangleList,
        strip_index_format: None,
        front_face: wgpu::FrontFace::Ccw,
        cull_mode: cull_backfaces.then_some(wgpu::Face::Back),
        unclipped_depth: false,
        polygon_mode: wgpu::PolygonMode::Fill,
        conservative: false,
    };

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(if cull_backfaces {
            "naso-render-pipeline-cull"
        } else {
            "naso-render-pipeline"
        }),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(vertex_layout)],
        },
        primitive,
        depth_stencil: Some(wgpu::DepthStencilState {
            format: DEPTH_FORMAT,
            depth_write_enabled: Some(true),
            depth_compare: Some(wgpu::CompareFunction::Less),
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &targets,
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn create_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
    label: &str,
) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    })
}

fn create_targets(device: &wgpu::Device, width: u32, height: u32) -> Targets {
    let make = |format: wgpu::TextureFormat, label: &str| {
        let texture = create_texture(device, width, height, format, label);
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        Target { texture, view }
    };
    Targets {
        face: make(FACE_FORMAT, "naso-render-face-id"),
        bary: make(BARY_FORMAT, "naso-render-barycentric"),
        cam_z: make(CAM_Z_FORMAT, "naso-render-camera-z"),
        normal: make(NORMAL_FORMAT, "naso-render-normal"),
        uv: make(UV_FORMAT, "naso-render-uv"),
    }
}

fn create_depth(device: &wgpu::Device, width: u32, height: u32) -> Target {
    let texture = create_texture(device, width, height, DEPTH_FORMAT, "naso-render-depth");
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    Target { texture, view }
}

fn color_attachment(
    view: &wgpu::TextureView,
    clear: wgpu::Color,
) -> wgpu::RenderPassColorAttachment<'_> {
    wgpu::RenderPassColorAttachment {
        view,
        depth_slice: None,
        resolve_target: None,
        ops: wgpu::Operations {
            load: wgpu::LoadOp::Clear(clear),
            store: wgpu::StoreOp::Store,
        },
    }
}

/// 256 bayt satır hizasına yuvarlar.
fn aligned_row_bytes(width: u32, bytes_per_pixel: u32) -> u32 {
    let row = width * bytes_per_pixel;
    let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    row.div_ceil(alignment) * alignment
}

fn make_readback(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    bytes_per_pixel: u32,
    label: &str,
) -> Readback {
    let bytes_per_row = aligned_row_bytes(width, bytes_per_pixel);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: u64::from(bytes_per_row) * u64::from(height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    Readback {
        buffer,
        bytes_per_row,
        bytes_per_pixel,
    }
}

fn copy_out(
    encoder: &mut wgpu::CommandEncoder,
    texture: &wgpu::Texture,
    readback: &Readback,
    width: u32,
    height: u32,
) {
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback.buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(readback.bytes_per_row),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
}

/// Buffer'ı eşler, bekler ve satır dolgusunu kaldırarak baytları döner.
fn read_mapped(
    gpu: &GpuRenderer,
    readback: &Readback,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, RenderError> {
    let (sender, receiver) = mpsc::channel();
    readback
        .buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = sender.send(result);
        });
    gpu.device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .map_err(|error| RenderError::Gpu(format!("poll başarısız: {error}")))?;
    receiver
        .recv()
        .map_err(|error| RenderError::Gpu(format!("map kanalı kapandı: {error}")))?
        .map_err(|error| RenderError::Gpu(format!("buffer eşlenemedi: {error}")))?;

    let mapped = readback
        .buffer
        .slice(..)
        .get_mapped_range()
        .map_err(|error| RenderError::Gpu(format!("eşlenmiş aralık okunamadı: {error}")))?;
    let row_bytes = width as usize * readback.bytes_per_pixel as usize;
    let mut bytes = Vec::with_capacity(row_bytes * height as usize);
    for row in 0..height as usize {
        let start = row * readback.bytes_per_row as usize;
        bytes.extend_from_slice(&mapped[start..start + row_bytes]);
    }
    drop(mapped);
    readback.buffer.unmap();
    Ok(bytes)
}

/// Hedef baytlarını [`RenderOutput`] alanlarına dönüştürür.
fn assemble_output(
    width: u32,
    height: u32,
    mesh: &TriMesh,
    opts: &RenderOptions,
    readbacks: &[Vec<u8>; 6],
) -> Result<RenderOutput, RenderError> {
    let face_ids: &[u32] = bytemuck::cast_slice(&readbacks[0]);
    let bary: &[[f32; 4]] = bytemuck::cast_slice(&readbacks[1]);
    let cam_z: &[f32] = bytemuck::cast_slice(&readbacks[2]);
    let normals: &[[f32; 4]] = bytemuck::cast_slice(&readbacks[3]);
    let uvs: &[[f32; 2]] = bytemuck::cast_slice(&readbacks[4]);
    let depth: &[f32] = bytemuck::cast_slice(&readbacks[5]);

    let len = width as usize * height as usize;
    let sizes = [
        face_ids.len(),
        bary.len(),
        cam_z.len(),
        normals.len(),
        uvs.len(),
        depth.len(),
    ];
    if sizes.iter().any(|&size| size != len) {
        return Err(RenderError::Gpu("beklenmeyen okuma boyutu".to_owned()));
    }
    let mut output = RenderOutput {
        width,
        height,
        depth: vec![f32::INFINITY; len],
        face_id: vec![u32::MAX; len],
        barycentric: vec![[0.0; 3]; len],
        silhouette: vec![0; len],
        normal: opts.want_normals.then(|| vec![[0.0; 3]; len]),
        uv: (opts.want_uv && mesh.uvs.is_some()).then(|| vec![[0.0; 2]; len]),
    };

    for index in 0..len {
        // Derinlik 1.0 = boş piksel (depth clear). Kapsanan fragment her
        // zaman z < far olduğu için z_ndc < 1.0 yazar.
        if depth[index] >= 1.0 {
            continue;
        }
        output.depth[index] = cam_z[index];
        output.face_id[index] = face_ids[index];
        output.barycentric[index] = [bary[index][0], bary[index][1], bary[index][2]];
        output.silhouette[index] = 1;
        if let Some(target) = output.normal.as_mut() {
            target[index] = [normals[index][0], normals[index][1], normals[index][2]];
        }
        if let Some(target) = output.uv.as_mut() {
            target[index] = uvs[index];
        }
    }

    Ok(output)
}

/// CPU yoluyla aynı boş çıktıyı üretir.
fn empty_output(width: u32, height: u32, mesh: &TriMesh, opts: &RenderOptions) -> RenderOutput {
    let len = width as usize * height as usize;
    RenderOutput {
        width,
        height,
        depth: vec![f32::INFINITY; len],
        face_id: vec![u32::MAX; len],
        barycentric: vec![[0.0; 3]; len],
        silhouette: vec![0; len],
        normal: opts.want_normals.then(|| vec![[0.0; 3]; len]),
        uv: (opts.want_uv && mesh.uvs.is_some()).then(|| vec![[0.0; 2]; len]),
    }
}

/// Near düzlemine göre süzülmüş, "unwelded" köşe listesi.
fn build_vertices(mesh: &TriMesh, cam: &Camera, opts: &RenderOptions) -> Vec<Vertex> {
    let normals = if opts.want_normals {
        Some(match &mesh.normals {
            Some(normals) => normals.clone(),
            None => mesh.compute_vertex_normals(),
        })
    } else {
        None
    };
    let normals_camera = normals.map(|normals| {
        normals
            .into_iter()
            .map(|normal| {
                [
                    dot3(cam.rotation[0], normal) as f32,
                    dot3(cam.rotation[1], normal) as f32,
                    dot3(cam.rotation[2], normal) as f32,
                ]
            })
            .collect::<Vec<[f32; 3]>>()
    });
    let uvs = if opts.want_uv {
        mesh.uvs.as_ref()
    } else {
        None
    };

    const BARY: [[f32; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

    let mut vertices = Vec::with_capacity(mesh.faces.len() * 3);
    for (face_index, face) in mesh.faces.iter().enumerate() {
        let mut usable = true;
        for &vertex in face {
            let position = cam.world_to_camera(mesh.positions[vertex as usize]);
            if !position.iter().all(|value| value.is_finite()) || position[2] <= opts.near {
                usable = false;
                break;
            }
        }
        if !usable {
            continue;
        }

        for (corner, &vertex) in face.iter().enumerate() {
            let vertex_index = vertex as usize;
            vertices.push(Vertex {
                position: [
                    mesh.positions[vertex_index][0] as f32,
                    mesh.positions[vertex_index][1] as f32,
                    mesh.positions[vertex_index][2] as f32,
                ],
                normal: normals_camera
                    .as_ref()
                    .map_or([0.0; 3], |values| values[vertex_index]),
                uv: uvs.map_or([0.0; 2], |values| {
                    [
                        values[vertex_index][0] as f32,
                        values[vertex_index][1] as f32,
                    ]
                }),
                face_id: face_index as u32,
                bary: BARY[corner],
            });
        }
    }
    vertices
}

/// Sahne sınır kutusundan, kamera merkezine göre güvenli bir `far` seçer.
fn scene_far(mesh: &TriMesh, cam: &Camera, near: f64) -> f64 {
    let center = cam.camera_center();
    let mut max_distance: f64 = 0.0;
    if let Some((min, max)) = mesh.bounding_box() {
        for corner in 0..8 {
            let point = [
                if corner & 1 == 0 { min[0] } else { max[0] },
                if corner & 2 == 0 { min[1] } else { max[1] },
                if corner & 4 == 0 { min[2] } else { max[2] },
            ];
            let distance = distance3(center, point);
            if distance > max_distance {
                max_distance = distance;
            }
        }
    }
    (max_distance * 1.01 + 1e-3).max(near * 1.001 + 1e-3)
}

fn dot3(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn distance3(a: [f64; 3], b: [f64; 3]) -> f64 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    let dz = a[2] - b[2];
    (dx * dx + dy * dy + dz * dz).sqrt()
}
