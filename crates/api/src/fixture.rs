use std::f64::consts::{PI, TAU};

use naso_contracts::{
    GEOMETRY_SCHEMA_VERSION, GeometryResult, JobId, JobRequest, NoseMeasurements, ScaleInfo,
    ScaleSource, ViewUse,
};
use naso_glb::{GlbScene, write_glb};
use naso_mesh::TriMesh;

const SLICES: u32 = 12;
const LATITUDES: u32 = 8;
const VERTEX_COUNT: u32 = 2 + (LATITUDES - 1) * SLICES;

/// Metre birimli, +Y yukarı ve +Z ileri yönlü deterministik elipsoit yüz üretir.
/// +Z yönündeki burun çıkıntısı arayüzde yüzün yönünü belirginleştirir.
pub fn fixture_mesh() -> TriMesh {
    let mut positions = vec![[0.0, 0.10, 0.0]];
    for latitude in 1..LATITUDES {
        let theta = PI * f64::from(latitude) / f64::from(LATITUDES);
        for slice in 0..SLICES {
            let phi = TAU * f64::from(slice) / f64::from(SLICES);
            let x = 0.075 * theta.sin() * phi.cos();
            let y = 0.10 * theta.cos();
            let mut z = 0.09 * theta.sin() * phi.sin();
            if z > 0.0 {
                z += 0.025 * (z / 0.09).powi(12);
            }
            positions.push([x, y, z]);
        }
    }
    positions.push([0.0, -0.10, 0.0]);

    let mut faces = Vec::new();
    for slice in 0..SLICES {
        let next = (slice + 1) % SLICES;
        faces.push([0, 1 + next, 1 + slice]);
        for ring in 0..LATITUDES - 2 {
            let upper = 1 + ring * SLICES;
            let lower = upper + SLICES;
            faces.push([upper + slice, upper + next, lower + slice]);
            faces.push([upper + next, lower + next, lower + slice]);
        }
        let last = 1 + (LATITUDES - 2) * SLICES;
        faces.push([last + slice, last + next, VERTEX_COUNT - 1]);
    }

    match TriMesh::new(positions, faces) {
        Ok(mesh) => mesh.with_vertex_normals(),
        Err(_) => unreachable!("Sabit fikstür geometrisi geçerli olmalıdır."),
    }
}

/// Fikstür yüzünü GLB olarak yazar; aynı süreçte her çağrı aynı baytları üretir.
pub fn fixture_glb() -> Vec<u8> {
    let scene = GlbScene {
        mesh: fixture_mesh(),
        texture: None,
        name: Some("sahte-yuz".into()),
        extras: None,
    };
    match write_glb(&scene) {
        Ok(bytes) => bytes,
        Err(_) => unreachable!("Sabit fikstür sahnesi GLB olarak yazılabilmelidir."),
    }
}

/// Birim köşe eşlemeli, geçerli ve açıkça sahte ölçümlü geometri sonucu üretir.
/// Kullanılan görünümler istek sırasını korur; atlanan görünüm yoktur.
pub fn fixture_result(job_id: &JobId, request: &JobRequest) -> GeometryResult {
    GeometryResult {
        schema_version: GEOMETRY_SCHEMA_VERSION,
        job_id: job_id.clone(),
        template_hash: "fixture".into(),
        glb_file_id: "fixture-glb".into(),
        rig_file_id: "fixture-rig".into(),
        rig_vertex_count: VERTEX_COUNT,
        glb_to_rig_vertex: (0..VERTEX_COUNT).collect(),
        scale: ScaleInfo {
            factor: 1.0,
            sigma_rel: 0.0,
            source: ScaleSource::IpdPrior,
            estimated: true,
        },
        measurements: NoseMeasurements {
            nose_length_mm: Some(50.0),
            tip_projection_mm: Some(25.0),
            alar_width_mm: Some(35.0),
            nasofrontal_angle_deg: Some(130.0),
            nasolabial_angle_deg: Some(100.0),
            dorsal_deviation_mm: Some(0.0),
        },
        used_views: request
            .media
            .iter()
            .map(|media| ViewUse {
                file_id: media.file_id.clone(),
                view: media.view,
            })
            .collect(),
        skipped_views: Vec::new(),
    }
}
