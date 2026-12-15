//! Sentetik videoyu diske yazar: `cargo run -p naso-refine --example synth_video -- <çıkış_dizini>`.
//!
//! Dik görüntüler PGM (P5, 8 bit), kameralar `cameras.txt` (satır başına bir kare).

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use naso_refine::recon::rotate_gray;
use naso_refine::recon::synth::{Degradations, SyntheticVideoConfig, make_synthetic_video};

fn main() {
    let Some(dir) = std::env::args().nth(1).map(PathBuf::from) else {
        eprintln!("hata: çıkış dizini verilmedi. Kullanım: synth_video <çıkış_dizini>");
        std::process::exit(2);
    };
    if let Err(e) = run(&dir) {
        eprintln!("hata: {e}");
        std::process::exit(1);
    }
}

fn run(dir: &PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    fs::create_dir_all(dir)?;
    let cfg = SyntheticVideoConfig {
        quarter_turns_cw: 1,
        degradations: Degradations {
            noise_sigma: 0.01,
            motion_blur_subframes: 3,
            specular_strength: 0.15,
            head_jitter_deg: 1.0,
            head_jitter_mm: 2.0,
            expression_amp_mm: 3.0,
            ..Degradations::default()
        },
        ..SyntheticVideoConfig::default()
    };
    let v = make_synthetic_video(&cfg)?;
    let mut cams = String::from(
        "# kare dosya t_ms fx fy cx cy genişlik yükseklik R(9, satır öncelikli) t(3) ifade_m\n",
    );
    for (k, f) in v.frames.iter().enumerate() {
        let (up, w, h) = rotate_gray(&f.raw, f.raw_width, f.raw_height, v.quarter_turns_cw);
        let name = format!("frame_{k:03}.pgm");
        let mut bytes = format!("P5\n{w} {h}\n255\n").into_bytes();
        bytes.extend(
            up.iter()
                .map(|&p| (p.clamp(0.0, 1.0) * 255.0).round() as u8),
        );
        fs::write(dir.join(&name), bytes)?;
        let c = &f.camera;
        write!(
            cams,
            "{k} {name} {:.3} {} {} {} {} {} {}",
            f.timestamp_ms, c.fx, c.fy, c.cx, c.cy, c.width, c.height
        )?;
        for v in c.rotation.iter().flatten().chain(&c.translation) {
            write!(cams, " {v}")?;
        }
        writeln!(cams, " {}", f.expression_amp_m)?;
    }
    fs::write(dir.join("cameras.txt"), cams)?;
    println!("{} kare yazıldı: {}", v.frames.len(), dir.display());
    Ok(())
}
