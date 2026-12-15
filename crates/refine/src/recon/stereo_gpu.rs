//! Plane-sweep stereonun wgpu (WGSL compute) arka ucu.
//!
//! [`CpuPlaneSweep`](super::stereo::CpuPlaneSweep) ile aynı girdi/çıktı ve aynı
//! kararlar: öncül derinlik/normal haritası CPU'da render edilir; düzlem × piksel
//! × komşu ZNCC maliyeti, komşular arası birleşim, en iyi düzlem seçimi, güven ve
//! alt-adım derinlik GPU'da (f32) hesaplanır. Büyük çağrılarda TDR'den kaçınmak
//! için maliyet/seçim aşamaları satır bantlarına bölünür; her bant ayrı gönderilip
//! beklenir.

use std::sync::mpsc;

use bytemuck::{Pod, Zeroable};
use naso_mesh::TriMesh;
use naso_render::{CpuRenderer, RenderOptions, Renderer};

use crate::error::RefineError;
use crate::recon::stereo::{
    DepthEstimator, DepthMap, Rel, StereoConfig, StereoFrame, pivot_of, select_neighbors,
    validate_config, validate_frames,
};

/// Bir bantta en çok (piksel × düzlem) iş parçacığı sayısı.
const BAND_THREADS: u64 = 1 << 21;
/// WGSL tarafındaki en çok komşu sayısı.
const MAX_NEIGHBORS: usize = 16;
const WORKGROUP: u64 = 64;

/// WGSL `Params` ile aynı düzen.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct Params {
    w: u32,
    h: u32,
    hw: u32,
    side: u32,
    nd: u32,
    half: u32,
    n_nbr: u32,
    kept: u32,
    row0: u32,
    rows: u32,
    excl: u32,
    pad0: u32,
    step: f32,
    min_var: f32,
    min_conf: f32,
    pad1: f32,
    intr: [f32; 4],
}

/// WGSL `Nbr` ile aynı düzen.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct GpuNbr {
    off: u32,
    w: u32,
    h: u32,
    pad: u32,
    intr: [f32; 4],
    r0: [f32; 4],
    r1: [f32; 4],
    r2: [f32; 4],
    t: [f32; 4],
}

/// wgpu compute plane-sweep tahmincisi.
#[derive(Debug)]
pub struct GpuPlaneSweep {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    p_info: wgpu::ComputePipeline,
    p_costs: wgpu::ComputePipeline,
    p_select: wgpu::ComputePipeline,
    adapter_name: String,
    max_buffer: u64,
    max_groups: u32,
}

fn gpu_err(what: &str, e: impl std::fmt::Display) -> RefineError {
    RefineError::Gpu(format!("{what}: {e}"))
}

impl GpuPlaneSweep {
    /// Bir GPU adaptörü ve cihazı bulur; yoksa [`RefineError::Gpu`] döner.
    pub fn new() -> Result<Self, RefineError> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| gpu_err("uygun GPU adaptörü bulunamadı", e))?;
        let limits = adapter.limits();
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("naso-refine-gpu"),
            required_features: wgpu::Features::empty(),
            required_limits: limits.clone(),
            default_queue: wgpu::QueueDescriptor {
                label: Some("naso-refine-queue"),
            },
            experimental_features: wgpu::ExperimentalFeatures::disabled(),
            memory_hints: wgpu::MemoryHints::Performance,
            trace: wgpu::Trace::Off,
        };
        let (device, queue) = pollster::block_on(adapter.request_device(&descriptor))
            .map_err(|e| gpu_err("cihaz oluşturulamadı", e))?;
        let adapter_name = adapter.get_info().name;

        let entry = |binding: u32, ty: wgpu::BufferBindingType| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let ro = wgpu::BufferBindingType::Storage { read_only: true };
        let rw = wgpu::BufferBindingType::Storage { read_only: false };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("naso-refine-ps-layout"),
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, ro),
                entry(2, ro),
                entry(3, ro),
                entry(4, ro),
                entry(5, rw),
                entry(6, rw),
                entry(7, rw),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("naso-refine-ps-pipeline-layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("naso-refine-plane-sweep"),
            source: wgpu::ShaderSource::Wgsl(include_str!("plane_sweep.wgsl").into()),
        });
        let make = |name: &'static str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(name),
                layout: Some(&pl),
                module: &module,
                entry_point: Some(name),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let (p_info, p_costs, p_select) = (make("pixel_info"), make("costs"), make("select_plane"));

        Ok(Self {
            device,
            queue,
            layout,
            p_info,
            p_costs,
            p_select,
            adapter_name,
            max_buffer: limits
                .max_storage_buffer_binding_size
                .min(limits.max_buffer_size),
            max_groups: limits.max_compute_workgroups_per_dimension,
        })
    }

    /// Seçilen GPU adaptörünün adı.
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    fn storage(&self, label: &str, bytes: &[u8]) -> Result<wgpu::Buffer, RefineError> {
        let size = (bytes.len() as u64).max(16);
        if size > self.max_buffer {
            return Err(RefineError::Gpu(format!(
                "{label}: tampon {size} bayt, sınır {}",
                self.max_buffer
            )));
        }
        let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_DST
                | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&buf, 0, bytes);
        Ok(buf)
    }

    fn zeroed(&self, label: &str, size: u64) -> Result<wgpu::Buffer, RefineError> {
        if size > self.max_buffer {
            return Err(RefineError::Gpu(format!(
                "{label}: tampon {size} bayt, sınır {}",
                self.max_buffer
            )));
        }
        Ok(self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: size.max(16),
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        }))
    }

    /// `threads` iş parçacığı için 2B dağıtım boyutları.
    fn dims(&self, threads: u64) -> (u32, u32) {
        let groups = threads.div_ceil(WORKGROUP).max(1);
        let x = groups.min(u64::from(self.max_groups));
        (x as u32, groups.div_ceil(x) as u32)
    }

    fn wait(&self) -> Result<(), RefineError> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: None,
            })
            .map(|_| ())
            .map_err(|e| gpu_err("poll başarısız", e))
    }
}

impl DepthEstimator for GpuPlaneSweep {
    fn estimate(
        &self,
        frames: &[StereoFrame],
        reference: usize,
        prior_mesh: &TriMesh,
        cfg: &StereoConfig,
    ) -> Result<DepthMap, RefineError> {
        validate_config(cfg)?;
        validate_frames(frames)?;
        if reference >= frames.len() {
            return Err(RefineError::ReferenceIndex {
                reference,
                frames: frames.len(),
            });
        }
        let pivot = pivot_of(prior_mesh)?;
        let nbr_idx = select_neighbors(frames, reference, cfg.neighbors, pivot);
        if nbr_idx.is_empty() {
            return Err(RefineError::NoNeighbors { reference });
        }
        if nbr_idx.len() > MAX_NEIGHBORS {
            return Err(RefineError::InvalidConfig(
                "GPU arka ucu en çok 16 komşu destekler",
            ));
        }

        let rf = &frames[reference];
        let cam = &rf.camera;
        let (w, h) = (cam.width as usize, cam.height as usize);
        let opts = RenderOptions {
            want_normals: true,
            want_uv: false,
            ..RenderOptions::default()
        };
        let rendered = CpuRenderer.render(prior_mesh, cam, &opts)?;
        let normals = rendered.normal.unwrap_or_default();
        let prior: Vec<[f32; 4]> = (0..w * h)
            .map(|i| {
                let z = rendered.depth[i];
                let n = normals.get(i).copied().unwrap_or([0.0; 3]);
                if z.is_finite() && z > 0.0 {
                    [z, n[0], n[1], n[2]]
                } else {
                    [0.0; 4]
                }
            })
            .collect();

        // Komşu görüntüleri tek tamponda; her biri için ofset + göreli poz.
        let mut nbr_pixels: Vec<f32> = Vec::new();
        let mut nbrs: Vec<GpuNbr> = Vec::with_capacity(nbr_idx.len());
        for &i in &nbr_idx {
            let c = &frames[i].camera;
            let rel = Rel::new(cam, c);
            let f = |v: f64| v as f32;
            let row = |r: [f64; 3]| [f(r[0]), f(r[1]), f(r[2]), 0.0];
            nbrs.push(GpuNbr {
                off: nbr_pixels.len() as u32,
                w: c.width,
                h: c.height,
                pad: 0,
                intr: [f(c.fx), f(c.fy), f(c.cx), f(c.cy)],
                r0: row(rel.r[0]),
                r1: row(rel.r[1]),
                r2: row(rel.r[2]),
                t: [f(rel.t[0]), f(rel.t[1]), f(rel.t[2]), 0.0],
            });
            nbr_pixels.extend_from_slice(frames[i].image);
        }

        let half = (cfg.band_m / cfg.step_m).floor() as usize;
        let nd = 2 * half + 1;
        let hw = (cfg.window / 2) as usize;
        let side = 2 * hw + 1;
        let excl = ((0.003 / cfg.step_m).ceil() as u32).max(2);
        let n_nbr = nbrs.len();

        let ref_buf = self.storage("ps-ref", bytemuck::cast_slice(rf.image))?;
        let nbr_buf = self.storage("ps-nbr-img", bytemuck::cast_slice(&nbr_pixels))?;
        let nbr_meta = self.storage("ps-nbr-meta", bytemuck::cast_slice(&nbrs))?;
        let prior_buf = self.storage("ps-prior", bytemuck::cast_slice(&prior))?;
        let info_buf = self.zeroed("ps-info", (w * h * 16) as u64)?;
        let out_buf = self.zeroed("ps-out", (w * h * 8) as u64)?;

        let mut depth = vec![f32::INFINITY; w * h];
        let mut conf = vec![0.0f32; w * h];
        if h > 2 * hw && w > 2 * hw {
            let y_lo = hw;
            let y_hi = h - hw;
            let per_row = (w * nd) as u64;
            let rows_per_band = (BAND_THREADS / per_row).clamp(1, (y_hi - y_lo) as u64) as usize;
            let comb_buf = self.zeroed("ps-comb", rows_per_band as u64 * per_row * 4)?;

            let base = Params {
                w: w as u32,
                h: h as u32,
                hw: hw as u32,
                side: side as u32,
                nd: nd as u32,
                half: half as u32,
                n_nbr: n_nbr as u32,
                kept: (n_nbr / 2).max(1) as u32,
                row0: 0,
                rows: 0,
                excl,
                pad0: 0,
                step: cfg.step_m as f32,
                min_var: cfg.min_texture_var,
                min_conf: cfg.min_confidence,
                pad1: 0.0,
                intr: [cam.fx as f32, cam.fy as f32, cam.cx as f32, cam.cy as f32],
            };
            let bind = |p: &Params| {
                let ubuf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("ps-params"),
                    size: std::mem::size_of::<Params>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                });
                self.queue.write_buffer(&ubuf, 0, bytemuck::bytes_of(p));
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("ps-bind"),
                    layout: &self.layout,
                    entries: &[
                        entry_of(0, &ubuf),
                        entry_of(1, &nbr_meta),
                        entry_of(2, &ref_buf),
                        entry_of(3, &nbr_buf),
                        entry_of(4, &prior_buf),
                        entry_of(5, &info_buf),
                        entry_of(6, &comb_buf),
                        entry_of(7, &out_buf),
                    ],
                })
            };
            let run = |pass_list: &[(&wgpu::ComputePipeline, &wgpu::BindGroup, u64)]| {
                let mut enc = self
                    .device
                    .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("naso-refine-ps-encoder"),
                    });
                for &(pipe, bg, threads) in pass_list {
                    let (gx, gy) = self.dims(threads);
                    let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                        label: Some("naso-refine-ps-pass"),
                        timestamp_writes: None,
                    });
                    pass.set_pipeline(pipe);
                    pass.set_bind_group(0, bg, &[]);
                    pass.dispatch_workgroups(gx, gy, 1);
                }
                self.queue.submit(Some(enc.finish()));
                self.wait()
            };

            // Aşama 0: piksel bilgisi (tüm görüntü).
            let bg = bind(&base);
            run(&[(&self.p_info, &bg, (w * h) as u64)])?;

            // Aşama 1+2: satır bantları.
            let mut y = y_lo;
            while y < y_hi {
                let rows = rows_per_band.min(y_hi - y);
                let p = Params {
                    row0: y as u32,
                    rows: rows as u32,
                    ..base
                };
                let bg = bind(&p);
                run(&[
                    (&self.p_costs, &bg, rows as u64 * per_row),
                    (&self.p_select, &bg, (rows * w) as u64),
                ])?;
                y += rows;
            }

            // Geri okuma.
            let size = (w * h * 8) as u64;
            let readback = self.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ps-readback"),
                size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut enc = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("naso-refine-ps-readback"),
                });
            enc.copy_buffer_to_buffer(&out_buf, 0, &readback, 0, size);
            self.queue.submit(Some(enc.finish()));
            let (tx, rx) = mpsc::channel();
            readback.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                let _ = tx.send(r);
            });
            self.wait()?;
            rx.recv()
                .map_err(|e| gpu_err("map kanalı kapandı", e))?
                .map_err(|e| gpu_err("tampon eşlenemedi", e))?;
            {
                let mapped = readback
                    .slice(..)
                    .get_mapped_range()
                    .map_err(|e| gpu_err("eşlenmiş aralık okunamadı", e))?;
                let vals: &[[f32; 2]] = bytemuck::cast_slice(&mapped);
                for (i, v) in vals.iter().enumerate() {
                    if v[0] > 0.0 {
                        depth[i] = v[0];
                        conf[i] = v[1];
                    }
                }
            }
            readback.unmap();
        }
        Ok(DepthMap {
            depth,
            confidence: conf,
        })
    }
}

fn entry_of(binding: u32, buf: &wgpu::Buffer) -> wgpu::BindGroupEntry<'_> {
    wgpu::BindGroupEntry {
        binding,
        resource: buf.as_entire_binding(),
    }
}
