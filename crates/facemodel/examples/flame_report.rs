//! Gerçek bir `.nfm` modelinde (ör. FLAME 2023 Open) anatomik analiz, topoloji
//! ve rig hattını dener ve bulguları yazdırır. Model dosyası Git dışındadır.
//!
//! Kullanım:
//! `cargo run --release -p naso-facemodel --example flame_report -- models/flame/flame2023_open.nfm [--out <dizin>]`
//!
//! `--out` verilirse topoloji ve rig JSON dosyaları yalnız o dizine yazılır;
//! verilmezse hiçbir şey yazılmaz.

use std::path::PathBuf;

use naso_facemodel::FaceModel;
use naso_facemodel::rig::Rig;
use naso_facemodel::topology::{
    ReferenceVertices, RegionSpec, TopologyFile, detect_anatomy, regions_from_geometry,
};

fn main() {
    let mut model_path = PathBuf::from("models/flame/flame2023_open.nfm");
    let mut out_dir: Option<PathBuf> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--out" {
            out_dir = args.next().map(PathBuf::from);
            if out_dir.is_none() {
                eprintln!("--out için dizin verilmedi");
                return;
            }
        } else {
            model_path = PathBuf::from(arg);
        }
    }

    let model = FaceModel::load(&model_path).expect("model yüklenemedi");
    println!(
        "model: {} köşe, {} yüz, kaynak: {}",
        model.vertex_count(),
        model.face_count(),
        model.source()
    );
    let mesh = model.template_mesh();

    let anatomy = match detect_anatomy(&mesh) {
        Ok(anatomy) => anatomy,
        Err(error) => {
            println!("anatomi: HATA: {error}");
            return;
        }
    };
    println!(
        "anatomi: ölçek {:.1} mm, kafa genişliği {:.1} mm, gözler küreden: {}",
        anatomy.scale * 1000.0,
        anatomy.head_width * 1000.0,
        anatomy.eyes_detected
    );
    for (name, p) in anatomy.named_points() {
        println!(
            "  {name:18} x {:7.1}  y {:7.1}  z {:7.1} mm",
            p[0] * 1000.0,
            p[1] * 1000.0,
            p[2] * 1000.0
        );
    }
    let interocular = {
        let (l, r) = (anatomy.eye_center_left, anatomy.eye_center_right);
        ((l[0] - r[0]).powi(2) + (l[1] - r[1]).powi(2) + (l[2] - r[2]).powi(2)).sqrt()
    };
    println!("  göz merkezleri arası: {:.1} mm", interocular * 1000.0);

    let refs = ReferenceVertices::from_anatomy(&anatomy);
    println!("referans köşeler (anatomiden): {refs:?}");
    for (name, index) in [
        ("burun ucu", refs.nose_tip),
        ("çene", refs.chin),
        ("sol göz", refs.left_eye),
        ("sağ göz", refs.right_eye),
    ] {
        let p = mesh.positions[index as usize];
        println!(
            "  {name}: köşe {index} ({:.1}, {:.1}, {:.1}) mm",
            p[0] * 1000.0,
            p[1] * 1000.0,
            p[2] * 1000.0
        );
    }

    let spec = RegionSpec::from_anatomy(&mesh, &anatomy);
    let regions = regions_from_geometry(&mesh, &spec);
    for (name, set) in &regions.sets {
        let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
        for &v in set {
            for axis in 0..3 {
                lo[axis] = lo[axis].min(mesh.positions[v as usize][axis]);
                hi[axis] = hi[axis].max(mesh.positions[v as usize][axis]);
            }
        }
        if set.is_empty() {
            println!("bölge {name}: 0 köşe");
        } else {
            println!(
                "bölge {name}: {} köşe, boyut {:.1} x {:.1} x {:.1} mm",
                set.len(),
                (hi[0] - lo[0]) * 1000.0,
                (hi[1] - lo[1]) * 1000.0,
                (hi[2] - lo[2]) * 1000.0
            );
        }
    }

    let topo = match TopologyFile::build(&model, regions, refs) {
        Ok(topo) => {
            println!(
                "topoloji: tamam, {} bölünmüş köşe",
                topo.uv.split_vertex_count
            );
            topo
        }
        Err(error) => {
            println!("topoloji: HATA: {error}");
            return;
        }
    };

    let rig = match Rig::build_from_anatomy(&model, &topo, &anatomy) {
        Ok(rig) => {
            println!(
                "rig: {} nokta, {} araç",
                rig.landmarks.len(),
                rig.tools.len()
            );
            let measurements = rig.measurements(&mesh.positions);
            println!("ölçümler: {measurements:#?}");
            rig
        }
        Err(error) => {
            println!("rig: HATA: {error}");
            return;
        }
    };

    if let Some(dir) = out_dir {
        std::fs::create_dir_all(&dir).expect("çıktı dizini oluşturulamadı");
        std::fs::write(dir.join("topology.json"), topo.to_json())
            .expect("topology.json yazılamadı");
        std::fs::write(dir.join("rig.json"), rig.to_json()).expect("rig.json yazılamadı");
        println!("topology.json ve rig.json yazıldı: {}", dir.display());
    }
}
