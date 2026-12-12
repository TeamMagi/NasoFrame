//! Write a small synthetic M1 training fixture using the fit renderer.

use std::error::Error;
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::PathBuf;

use naso_facemodel::synthetic::tiny_model;
use naso_facemodel::topology::cylindrical_uv_split;
use naso_fit::{SyntheticConfig, make_dense_prior, make_multiview_case};

const SIZE: u32 = 48;
const TRAIN_IDENTITIES: u32 = 8;
const VALIDATION_IDENTITIES: u32 = 3;
const VIEWS: [f64; 3] = [-40.0, 0.0, 40.0];

fn main() -> Result<(), Box<dyn Error>> {
    let path = std::env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("usage: m1_fixture <output-file>")?;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let mut out = BufWriter::new(File::create_new(path)?);
    let model = tiny_model(42);
    let split = cylindrical_uv_split(&model.template_mesh());

    out.write_all(b"NASOM1V1")?;
    for field in [
        TRAIN_IDENTITIES * VIEWS.len() as u32,
        VALIDATION_IDENTITIES * VIEWS.len() as u32,
        SIZE,
        SIZE,
    ] {
        out.write_all(&field.to_le_bytes())?;
    }

    for identity in 0..TRAIN_IDENTITIES + VALIDATION_IDENTITIES {
        let case = make_multiview_case(
            &model,
            &SyntheticConfig {
                width: SIZE,
                height: SIZE,
                seed: u64::from(identity) + 100,
                pitch_deg: f64::from(identity % 3) * 6.0 - 6.0,
                ..SyntheticConfig::default()
            },
            &VIEWS,
        );
        let material = 0.58 + 0.025 * (identity % 5) as f32;
        for view in &case.views {
            let (uvs, normals) = make_dense_prior(&model, view, &split);
            for (index, (uv, normal)) in uvs.iter().zip(&normals).enumerate() {
                let pixel = if uv[0].is_finite() {
                    let shade = 0.35 + 0.65 * (0.4 * normal[0] - 0.91 * normal[2]).max(0.0);
                    let texture = 0.97 + 0.03 * (61.0 * uv[0] + 29.0 * uv[1]).sin();
                    let red = (material * shade * texture).min(1.0);
                    [
                        red,
                        0.78 * red,
                        0.65 * red,
                        normal[0],
                        normal[1],
                        normal[2],
                        uv[0],
                        uv[1],
                        1.0,
                    ]
                } else {
                    let shade = 0.12 + 0.002 * ((index + identity as usize * 3) % 19) as f32;
                    [
                        shade,
                        shade * 1.1,
                        shade * 1.3,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                        0.0,
                    ]
                };
                for channel in pixel {
                    out.write_all(&channel.to_le_bytes())?;
                }
            }
        }
    }
    out.flush()?;
    Ok(())
}
