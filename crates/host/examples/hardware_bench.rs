//! Sentetik girdilerle gerçek ingest aşamasının süre ve süreç RSS ölçümü.

use std::{
    io::{self, Write},
    process::ExitCode,
    sync::{Arc, mpsc},
    thread,
    time::{Duration, Instant},
};

use image::{ExtendedColorType, ImageEncoder, Rgb, RgbImage, codecs::png::PngEncoder};
use naso_contracts::{
    Artifacts, CancelToken, JOB_SCHEMA_VERSION, JobId, JobRequest, MediaInput, MediaKind,
    QualityMode, Stage, StageContext, StageError, ViewLabel,
};
use naso_imaging::{IngestLimits, IngestStage};
use naso_store::FileStore;
use serde_json::{Value, json};

#[path = "hardware_bench/memory.rs"]
mod memory;

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const VIEWS: [ViewLabel; 3] = [
    ViewLabel::Front,
    ViewLabel::LeftOblique,
    ViewLabel::RightOblique,
];
const RSS_INTERVAL: Duration = Duration::from_millis(20);
const USAGE: &str = "cargo run --release -p naso-host --example hardware_bench -- \
                     [--mode fast|high] [--iterations 1..50] [--warmups 0..50]";

struct Options {
    mode: QualityMode,
    iterations: usize,
    warmups: usize,
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> io::Result<Option<Self>> {
        let mut options = Self {
            mode: QualityMode::Fast,
            iterations: 5,
            warmups: 1,
        };
        while let Some(flag) = args.next() {
            match flag.as_str() {
                "--help" | "-h" => return Ok(None),
                "--mode" => {
                    options.mode = match args.next().as_deref() {
                        Some("fast") => QualityMode::Fast,
                        Some("high") => QualityMode::High,
                        _ => return Err(argument_error("--mode fast veya high olmalıdır.")),
                    };
                }
                "--iterations" => options.iterations = parse_count(args.next(), 1)?,
                "--warmups" => options.warmups = parse_count(args.next(), 0)?,
                _ => return Err(argument_error("Bilinmeyen ölçüm seçeneği.")),
            }
        }
        Ok(Some(options))
    }
}

fn argument_error(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, message)
}

fn parse_count(value: Option<String>, min: usize) -> io::Result<usize> {
    value
        .and_then(|value| value.parse().ok())
        .filter(|count| (min..=50).contains(count))
        .ok_or_else(|| argument_error("Tekrar sayısı izin verilen aralıkta olmalıdır."))
}

fn fixture(store: &FileStore, quality: QualityMode) -> io::Result<JobRequest> {
    let mut media = Vec::with_capacity(VIEWS.len());
    for (seed, view) in VIEWS.into_iter().enumerate() {
        let pixels = RgbImage::from_fn(WIDTH, HEIGHT, |x, y| {
            let band = x as usize / 8 + y as usize / 8 + seed * 19;
            Rgb([(x / 8) as u8, (y / 8) as u8, band as u8])
        });
        let mut encoded = Vec::new();
        PngEncoder::new(&mut encoded)
            .write_image(pixels.as_raw(), WIDTH, HEIGHT, ExtendedColorType::Rgb8)
            .map_err(|_| io::Error::other("Sentetik PNG üretilemedi."))?;
        let file_id = store
            .put(encoded.as_slice())
            .map_err(|_| io::Error::other("Sentetik girdi depoya yazılamadı."))?;
        media.push(MediaInput {
            file_id,
            kind: MediaKind::Photo,
            view: Some(view),
        });
    }
    Ok(JobRequest {
        schema_version: JOB_SCHEMA_VERSION,
        quality,
        media,
    })
}

fn context(request: &JobRequest) -> StageContext {
    StageContext::new(
        JobId("hardware-bench".to_owned()),
        request.clone(),
        Artifacts::new(),
        CancelToken::new(),
        Arc::new(|_| {}),
    )
}

fn measure(stage: &dyn Stage, ctx: &StageContext) -> Result<Value, StageError> {
    thread::scope(|scope| {
        let baseline = memory::resident_bytes();
        let (stop, stopped) = mpsc::channel::<()>();
        let samples = scope.spawn(move || {
            let mut peak = baseline;
            while let Err(mpsc::RecvTimeoutError::Timeout) = stopped.recv_timeout(RSS_INTERVAL) {
                peak = peak.max(memory::resident_bytes());
            }
            peak
        });

        let started = Instant::now();
        let result = stage.run(ctx);
        let elapsed = started.elapsed();
        let final_rss = memory::resident_bytes();
        // Göndericinin kapanması, aşama paniklese de kapsam bitmeden örnekleyiciyi uyandırır.
        drop(stop);
        let peak = samples.join().ok().flatten().max(baseline).max(final_rss);
        let _artifacts = result?;
        Ok(json!({
            "stage": stage.kind(),
            "elapsed_ms": elapsed.as_secs_f64() * 1000.0,
            "rss_before_bytes": baseline,
            "rss_after_bytes": final_rss,
            "rss_sampled_peak_bytes": peak,
        }))
    })
}

fn stage_error(_: StageError) -> io::Error {
    io::Error::other("Sentetik girdinin ingest aşaması başarısız oldu.")
}

fn run() -> io::Result<()> {
    let Some(options) = Options::parse(std::env::args().skip(1))? else {
        println!("{USAGE}");
        return Ok(());
    };
    let directory =
        tempfile::tempdir().map_err(|_| io::Error::other("Geçici ölçüm dizini açılamadı."))?;
    let store = Arc::new(
        FileStore::open_with_key(directory.path(), &[42; 32])
            .map_err(|_| io::Error::other("Sentetik ölçüm deposu açılamadı."))?,
    );
    let request = fixture(&store, options.mode)?;
    let stage = IngestStage::new(store, IngestLimits::default());

    for _ in 0..options.warmups {
        let _artifacts = stage.run(&context(&request)).map_err(stage_error)?;
    }
    let measurements = (0..options.iterations)
        .map(|_| measure(&stage, &context(&request)).map_err(stage_error))
        .collect::<Result<Vec<_>, _>>()?;

    let report = json!({
        "schema_version": 1,
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "quality": options.mode,
        "execution": "cpu",
        "fixture": {
            "format": "synthetic_rgb_png",
            "width": WIDTH,
            "height": HEIGHT,
            "images": VIEWS.len(),
        },
        "warmups": options.warmups,
        "iterations": options.iterations,
        "memory_metric": "sampled_process_rss_bytes",
        "rss_sampling_interval_ms": RSS_INTERVAL.as_millis(),
        "measurements": measurements,
    });
    let mut stdout = io::stdout().lock();
    serde_json::to_writer_pretty(&mut stdout, &report)?;
    writeln!(stdout)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quality_and_repeat_bounds() {
        let options = Options::parse(
            ["--mode", "high", "--iterations", "2", "--warmups", "0"]
                .into_iter()
                .map(str::to_owned),
        )
        .unwrap()
        .unwrap();
        assert_eq!(options.mode, QualityMode::High);
        assert_eq!(options.iterations, 2);
        assert_eq!(options.warmups, 0);
        assert!(Options::parse(["--iterations", "0"].into_iter().map(str::to_owned)).is_err());
    }
}
