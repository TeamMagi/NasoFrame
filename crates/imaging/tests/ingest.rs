//! Tamamı bellekte üretilen sentetik ingest girdileriyle güvenlik ve sözleşme testleri.

use std::collections::BTreeMap;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

use image::{ExtendedColorType, ImageEncoder};
use naso_contracts::{
    Artifacts, CancelToken, ErrorCode, FrameSource, IngestedPhotos, IntrinsicsSource,
    JOB_SCHEMA_VERSION, JobId, JobRequest, MediaInput, MediaKind, QualityMode, Stage, StageContext,
    StageKind, ViewLabel,
};
use naso_imaging::{IngestLimits, IngestStage, MediaSource, decode_photo};
use naso_store::{FileStore, StoreError};

fn png(width: u32, height: u32, bytes: &[u8], color: ExtendedColorType) -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(bytes, width, height, color)
        .unwrap();
    out
}

fn jpeg() -> Vec<u8> {
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 100)
        .encode(
            &[
                15, 20, 25, 55, 60, 65, 95, 100, 105, 135, 140, 145, 175, 180, 185, 215, 220, 225,
            ],
            3,
            2,
            ExtendedColorType::Rgb8,
        )
        .unwrap();
    out
}

fn app1(jpeg: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    out.extend_from_slice(&[0xff, 0xe1]);
    out.extend_from_slice(&u16::try_from(payload.len() + 2).unwrap().to_be_bytes());
    out.extend_from_slice(payload);
    out.extend_from_slice(&jpeg[2..]);
    out
}

fn exif_jpeg(jpeg: &[u8], orientation: u16, focal: u16) -> Vec<u8> {
    let mut tiff = b"II\x2a\x00\x08\x00\x00\x00".to_vec();
    tiff.extend_from_slice(&2_u16.to_le_bytes());
    // Ana IFD: yön ve EXIF alt dizinine işaretçi.
    tiff.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0]);
    tiff.extend_from_slice(&orientation.to_le_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&[0x69, 0x87, 4, 0, 1, 0, 0, 0]);
    tiff.extend_from_slice(&38_u32.to_le_bytes());
    tiff.extend_from_slice(&0_u32.to_le_bytes());
    // EXIF IFD: 35 mm eşdeğer odak uzaklığı.
    tiff.extend_from_slice(&1_u16.to_le_bytes());
    tiff.extend_from_slice(&[0x05, 0xa4, 3, 0, 1, 0, 0, 0]);
    tiff.extend_from_slice(&focal.to_le_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0_u32.to_le_bytes());
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend(tiff);
    app1(jpeg, &payload)
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (0_u32.wrapping_sub(crc & 1)));
        }
    }
    !crc
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], payload: &[u8]) {
    out.extend_from_slice(&u32::try_from(payload.len()).unwrap().to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(payload);
    let crc = crc32(&out[start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn png_header(width: u32, height: u32, depth: u8, color: u8) -> Vec<u8> {
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = width.to_be_bytes().to_vec();
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[depth, color, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    out
}

fn palette_png() -> Vec<u8> {
    let mut out = png_header(2, 1, 8, 3);
    chunk(&mut out, b"PLTE", &[10, 20, 30, 70, 80, 90]);
    chunk(&mut out, b"tRNS", &[255, 0]);
    // Tek saklanan DEFLATE bloğu ve Adler-32; filtre baytı ardından iki palet indeksi.
    let raw = [0_u8, 0, 1];
    let mut zlib = vec![0x78, 0x01, 0x01, 3, 0, 0xfc, 0xff];
    zlib.extend_from_slice(&raw);
    let (mut a, mut b) = (1_u32, 0_u32);
    for byte in raw {
        a = (a + u32::from(byte)) % 65521;
        b = (b + a) % 65521;
    }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    chunk(&mut out, b"IDAT", &zlib);
    chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn varsayilan_sinirlar() {
    let limits = IngestLimits::default();
    assert_eq!(limits.max_file_bytes, 50 * 1024 * 1024);
    assert_eq!(limits.max_dimension, 16384);
    assert_eq!(limits.max_pixels, 64_000_000);
    assert_eq!(limits.max_media, 32);
    assert_eq!(limits.max_total_rgb_bytes, 1536 * 1024 * 1024);
}

#[test]
fn sekiz_exif_yonu_asimetrik_goruntude_dogrudur() {
    let original = jpeg();
    let base = decode_photo(&original, &IngestLimits::default()).unwrap();
    let expected = [
        [0, 1, 2, 3, 4, 5],
        [2, 1, 0, 5, 4, 3],
        [5, 4, 3, 2, 1, 0],
        [3, 4, 5, 0, 1, 2],
        [0, 3, 1, 4, 2, 5],
        [3, 0, 4, 1, 5, 2],
        [5, 2, 4, 1, 3, 0],
        [2, 5, 1, 4, 0, 3],
    ];
    for (index, order) in expected.iter().enumerate() {
        let orientation = u16::try_from(index + 1).unwrap();
        let photo = decode_photo(
            &exif_jpeg(&original, orientation, 50),
            &IngestLimits::default(),
        )
        .unwrap();
        assert_eq!(u16::from(photo.info.exif_orientation), orientation);
        let dimensions = if orientation >= 5 { (2, 3) } else { (3, 2) };
        assert_eq!((photo.info.width, photo.info.height), dimensions);
        let rgb: Vec<_> = order
            .iter()
            .flat_map(|&i| base.rgb[i * 3..i * 3 + 3].iter().copied())
            .collect();
        assert_eq!(photo.rgb, rgb, "EXIF yönü {orientation}");
        assert_eq!(photo.info.source, FrameSource::Photo);
        let k = photo.info.intrinsics.unwrap();
        assert!((k.fx - 50.0 * 13_f64.sqrt() / 43.2666).abs() < 1e-10);
        assert_eq!(k.fx, k.fy);
        assert_eq!(k.cx, f64::from(dimensions.0) / 2.0);
        assert_eq!(k.cy, f64::from(dimensions.1) / 2.0);
        assert_eq!(photo.info.intrinsics_source, Some(IntrinsicsSource::Exif));
    }
}

#[test]
fn eksik_ve_bozuk_exif_guvenli_varsayilan_kullanir() {
    let original = jpeg();
    for bytes in [
        original.clone(),
        app1(&original, b"Exif\0\0bozuk"),
        exif_jpeg(&original, 0, 0),
        exif_jpeg(&original, 9, 0),
    ] {
        let photo = decode_photo(&bytes, &IngestLimits::default()).unwrap();
        assert_eq!(photo.info.exif_orientation, 1);
        assert!(photo.info.intrinsics.is_none());
        assert!(photo.info.intrinsics_source.is_none());
    }
}

#[test]
fn gri_alfa_onalti_bit_ve_palet_rgb8_olur() {
    let cases = [
        (
            png(2, 1, &[0, 173], ExtendedColorType::L8),
            vec![0, 0, 0, 173, 173, 173],
        ),
        (
            png(
                2,
                1,
                &[10, 20, 30, 0, 10, 20, 30, 255],
                ExtendedColorType::Rgba8,
            ),
            vec![255, 255, 255, 10, 20, 30],
        ),
        (
            png(
                1,
                1,
                &[0, 0, 0x80, 0x80, 0xff, 0xff],
                ExtendedColorType::Rgb16,
            ),
            vec![0, 128, 255],
        ),
        (palette_png(), vec![10, 20, 30, 255, 255, 255]),
    ];
    for (bytes, expected) in cases {
        let photo = decode_photo(&bytes, &IngestLimits::default()).unwrap();
        assert_eq!(photo.rgb, expected);
        assert_eq!(
            photo.rgb.len() as u64,
            u64::from(photo.info.width) * u64::from(photo.info.height) * 3
        );
    }
    let photo = decode_photo(
        &png(1, 1, &[0, 0, 0, 128], ExtendedColorType::Rgba8),
        &IngestLimits::default(),
    )
    .unwrap();
    assert_eq!(photo.rgb, [127, 127, 127]);
}

#[test]
fn bozuk_kesik_ve_desteklenmeyen_girdiler_reddedilir() {
    let valid_png = png(2, 1, &[4; 6], ExtendedColorType::Rgb8);
    let valid_jpeg = jpeg();
    let inputs = [
        vec![],
        vec![3, 89, 27, 42],
        b"GIF89a".to_vec(),
        b"\0\0\0\x18ftypheic\0\0\0\0heicmif1".to_vec(),
        valid_png[..20].to_vec(),
        valid_png[..valid_png.len() / 2].to_vec(),
        valid_jpeg[..20].to_vec(),
        valid_jpeg[..valid_jpeg.len() / 2].to_vec(),
        b"\xff\xd8\xff\xe0bozuk".to_vec(),
    ];
    for bytes in inputs {
        let error = decode_photo(&bytes, &IngestLimits::default()).unwrap_err();
        assert_eq!(error.info.code, ErrorCode::InvalidInput);
        assert!(!error.info.retryable);
        assert!(error.detail.is_none());
    }
}

#[test]
fn jpeg_son_isaretinden_sonraki_ek_veri_kabul_edilir() {
    let limits = IngestLimits::default();
    let original = jpeg();
    let base = decode_photo(&original, &limits).unwrap();
    // Telefonların hareketli fotoğraf ekleri gibi veri, görüntüden sonra gelir.
    let mut extended = original.clone();
    extended.extend_from_slice(b"SEFT\0\x01\x02\xff\x00sentetik-ek");
    assert_eq!(decode_photo(&extended, &limits).unwrap().rgb, base.rgb);
    // Üst veri içindeki son işaret, kesik görüntüyü tamamlanmış saydırmaz.
    let truncated = app1(&original[..original.len() - 2], b"Exif\0\0\xff\xd9");
    assert_eq!(
        decode_photo(&truncated, &limits).unwrap_err().info.code,
        ErrorCode::InvalidInput
    );
}

#[test]
fn bozuk_iend_ve_son_yardimci_parca_crc_reddedilir() {
    let mut bytes = png(1, 1, &[1, 2, 3], ExtendedColorType::Rgb8);
    *bytes.last_mut().unwrap() ^= 1;
    assert_eq!(
        decode_photo(&bytes, &IngestLimits::default())
            .unwrap_err()
            .info
            .code,
        ErrorCode::InvalidInput
    );

    let mut bytes = png(1, 1, &[1, 2, 3], ExtendedColorType::Rgb8);
    bytes.truncate(bytes.len() - 12);
    chunk(&mut bytes, b"tEXt", b"sentetik\0veri");
    *bytes.last_mut().unwrap() ^= 1;
    chunk(&mut bytes, b"IEND", &[]);
    assert_eq!(
        decode_photo(&bytes, &IngestLimits::default())
            .unwrap_err()
            .info
            .code,
        ErrorCode::InvalidInput
    );
}

#[test]
fn dev_ihdr_ve_tum_fotograf_sinirlari_cozmeden_reddedilir() {
    let error =
        decode_photo(&png_header(20000, 20000, 16, 6), &IngestLimits::default()).unwrap_err();
    assert_eq!(error.info.code, ErrorCode::InvalidInput);
    let bytes = png(3, 2, &[17; 18], ExtendedColorType::Rgb8);
    for limits in [
        IngestLimits {
            max_file_bytes: bytes.len() as u64 - 1,
            ..Default::default()
        },
        IngestLimits {
            max_dimension: 2,
            ..Default::default()
        },
        IngestLimits {
            max_pixels: 5,
            ..Default::default()
        },
        IngestLimits {
            max_total_rgb_bytes: 17,
            ..Default::default()
        },
    ] {
        assert_eq!(
            decode_photo(&bytes, &limits).unwrap_err().info.code,
            ErrorCode::InvalidInput
        );
    }
    let exact = IngestLimits {
        max_file_bytes: bytes.len() as u64,
        max_dimension: 3,
        max_pixels: 6,
        max_total_rgb_bytes: 18,
        ..Default::default()
    };
    assert!(decode_photo(&bytes, &exact).is_ok());
}

#[test]
fn dev_jpeg_basligi_cozmeden_reddedilir() {
    let mut bytes = jpeg();
    let sof = bytes
        .windows(2)
        .position(|pair| pair == [0xff, 0xc0])
        .unwrap();
    // SOF0: işaret, uzunluk, duyarlık, ardından yükseklik ve genişlik. Kenarlar sınırın
    // altında, piksel sayısı (256 MP) üstünde.
    bytes[sof + 5..sof + 7].copy_from_slice(&16_000_u16.to_be_bytes());
    bytes[sof + 7..sof + 9].copy_from_slice(&16_000_u16.to_be_bytes());
    let error = decode_photo(&bytes, &IngestLimits::default()).unwrap_err();
    assert_eq!(error.info.code, ErrorCode::InvalidInput);
    assert!(
        error.info.message.contains("sınır"),
        "{}",
        error.info.message
    );
}

#[derive(Default)]
struct Source {
    files: BTreeMap<String, Vec<u8>>,
    reads: AtomicUsize,
    size_override: Option<u64>,
    fail_size: bool,
    fail_read: bool,
    cancel_after_read: Option<CancelToken>,
}

impl MediaSource for Source {
    fn size(&self, id: &str) -> Result<u64, StoreError> {
        if self.fail_size {
            return Err(StoreError::Authentication);
        }
        if let Some(size) = self.size_override {
            return Ok(size);
        }
        self.files
            .get(id)
            .map(|bytes| bytes.len() as u64)
            .ok_or(StoreError::NotFound)
    }
    fn read(&self, id: &str) -> Result<Vec<u8>, StoreError> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        if let Some(cancel) = &self.cancel_after_read {
            cancel.cancel();
        }
        if self.fail_read {
            return Err(StoreError::Io(std::io::ErrorKind::PermissionDenied));
        }
        self.files.get(id).cloned().ok_or(StoreError::NotFound)
    }
}

fn media(id: &str, kind: MediaKind) -> MediaInput {
    MediaInput {
        file_id: id.into(),
        kind,
        view: Some(ViewLabel::LeftProfile),
    }
}

fn context(
    media: Vec<MediaInput>,
    cancel: CancelToken,
    progress: Arc<dyn Fn(f32) + Send + Sync>,
) -> StageContext {
    StageContext::new(
        JobId("sentetik-is".into()),
        JobRequest {
            schema_version: JOB_SCHEMA_VERSION,
            quality: QualityMode::Fast,
            media,
        },
        Artifacts::new(),
        cancel,
        progress,
    )
}

fn simple_context(media: Vec<MediaInput>) -> StageContext {
    context(media, CancelToken::new(), Arc::new(|_| {}))
}

fn stage_error(stage: &IngestStage, ctx: &StageContext) -> naso_contracts::StageError {
    match stage.run(ctx) {
        Ok(_) => panic!("Aşamanın hata vermesi bekleniyordu."),
        Err(error) => error,
    }
}

#[test]
fn asama_sirayi_bilgileri_videolari_ve_ilerlemeyi_korur() {
    let source = Arc::new(Source {
        files: [
            ("ilk".into(), png(1, 1, &[7, 8, 9], ExtendedColorType::Rgb8)),
            ("son".into(), jpeg()),
        ]
        .into(),
        ..Default::default()
    });
    let stage = IngestStage::new(source.clone(), IngestLimits::default());
    assert_eq!(stage.kind(), StageKind::Ingest);
    assert!(!stage.needs_gpu());
    let progress = Arc::new(Mutex::new(Vec::new()));
    let captured = progress.clone();
    let video = media("video", MediaKind::Video);
    let ctx = context(
        vec![
            media("ilk", MediaKind::Photo),
            video.clone(),
            media("son", MediaKind::Photo),
        ],
        CancelToken::new(),
        Arc::new(move |p| captured.lock().unwrap().push(p)),
    );
    let artifacts = stage.run(&ctx).unwrap();
    let result = artifacts.require::<IngestedPhotos>().unwrap();
    assert_eq!(result.photos.len(), 2);
    assert_eq!(result.videos, [video]);
    assert_eq!(source.reads.load(Ordering::Relaxed), 2);
    assert_eq!(result.photos[0].info.file_id, "ilk");
    assert_eq!(result.photos[1].info.file_id, "son");
    for photo in &result.photos {
        assert_eq!(photo.info.requested_view, Some(ViewLabel::LeftProfile));
        assert!(photo.info.detected_view.is_none());
        assert!(photo.info.yaw_deg.is_none());
        assert!(photo.info.pitch_deg.is_none());
        assert!(photo.info.roll_deg.is_none());
    }
    let progress = progress.lock().unwrap();
    assert!(progress.len() >= 4);
    assert_eq!(progress.first(), Some(&0.0));
    assert_eq!(progress.last(), Some(&1.0));
    assert!(progress.windows(2).all(|p| p[0] <= p[1]));
}

#[test]
fn asama_hatalari_dosya_ve_gorunum_tasir() {
    let ctx = simple_context(vec![media("girdi", MediaKind::Photo)]);
    for (source, code, retryable) in [
        (Source::default(), ErrorCode::NotFound, false),
        (
            Source {
                files: [("girdi".into(), vec![1, 2, 3])].into(),
                ..Default::default()
            },
            ErrorCode::InvalidInput,
            false,
        ),
        (
            Source {
                fail_size: true,
                ..Default::default()
            },
            ErrorCode::Internal,
            true,
        ),
        (
            Source {
                size_override: Some(1),
                fail_read: true,
                ..Default::default()
            },
            ErrorCode::Internal,
            true,
        ),
        (
            Source {
                size_override: Some(1),
                ..Default::default()
            },
            ErrorCode::NotFound,
            false,
        ),
    ] {
        let stage = IngestStage::new(Arc::new(source), IngestLimits::default());
        let error = stage_error(&stage, &ctx);
        assert_eq!(error.info.code, code);
        assert_eq!(error.info.stage, Some(StageKind::Ingest));
        assert_eq!(error.info.file_id.as_deref(), Some("girdi"));
        assert_eq!(error.info.view, Some(ViewLabel::LeftProfile));
        assert_eq!(error.info.retryable, retryable);
        assert!(error.detail.is_none());
    }
}

#[test]
fn dosya_boyutu_okumadan_once_ve_okuma_sonrasi_denetlenir() {
    let source = Arc::new(Source {
        size_override: Some(51 * 1024 * 1024),
        ..Default::default()
    });
    let stage = IngestStage::new(source.clone(), IngestLimits::default());
    let ctx = simple_context(vec![media("girdi", MediaKind::Photo)]);
    assert_eq!(stage_error(&stage, &ctx).info.code, ErrorCode::InvalidInput);
    assert_eq!(source.reads.load(Ordering::Relaxed), 0);
    let bytes = png(1, 1, &[1, 2, 3], ExtendedColorType::Rgb8);
    let source = Arc::new(Source {
        files: [("girdi".into(), bytes)].into(),
        size_override: Some(1),
        ..Default::default()
    });
    let stage = IngestStage::new(
        source,
        IngestLimits {
            max_file_bytes: 2,
            ..Default::default()
        },
    );
    assert_eq!(stage_error(&stage, &ctx).info.code, ErrorCode::InvalidInput);
}

#[test]
fn toplam_rgb_ve_medya_siniri_uygulanir() {
    let bytes = png(2, 1, &[1; 6], ExtendedColorType::Rgb8);
    let source = Arc::new(Source {
        files: [("a".into(), bytes.clone()), ("b".into(), bytes)].into(),
        ..Default::default()
    });
    let ctx = simple_context(vec![
        media("a", MediaKind::Photo),
        media("b", MediaKind::Photo),
    ]);
    let stage = IngestStage::new(
        source.clone(),
        IngestLimits {
            max_total_rgb_bytes: 11,
            ..Default::default()
        },
    );
    let error = stage_error(&stage, &ctx);
    assert_eq!(error.info.code, ErrorCode::InvalidInput);
    assert_eq!(error.info.file_id.as_deref(), Some("b"));
    let stage = IngestStage::new(
        source.clone(),
        IngestLimits {
            max_total_rgb_bytes: 12,
            ..Default::default()
        },
    );
    assert!(stage.run(&ctx).is_ok());
    let stage = IngestStage::new(
        source,
        IngestLimits {
            max_media: 1,
            ..Default::default()
        },
    );
    assert_eq!(stage_error(&stage, &ctx).info.code, ErrorCode::InvalidInput);
}

#[test]
fn yalniz_video_algilamaya_birakilir_bos_istek_ve_iptal_reddedilir() {
    let source = Arc::new(Source::default());
    let stage = IngestStage::new(source.clone(), IngestLimits::default());
    let error = stage_error(&stage, &simple_context(vec![]));
    assert_eq!(error.info.code, ErrorCode::InvalidInput);
    assert!(error.info.file_id.is_none());
    let video = media("video", MediaKind::Video);
    let artifacts = stage.run(&simple_context(vec![video.clone()])).unwrap();
    let inputs = artifacts.require::<IngestedPhotos>().unwrap();
    assert!(inputs.photos.is_empty());
    assert_eq!(inputs.videos, [video]);
    for timed_out in [false, true] {
        let cancel = CancelToken::new();
        if timed_out {
            cancel.time_out();
        } else {
            cancel.cancel();
        }
        let ctx = context(
            vec![media("girdi", MediaKind::Photo)],
            cancel,
            Arc::new(|_| {}),
        );
        assert_eq!(
            stage_error(&stage, &ctx).info.code,
            if timed_out {
                ErrorCode::Timeout
            } else {
                ErrorCode::Cancelled
            }
        );
    }
    assert_eq!(source.reads.load(Ordering::Relaxed), 0);
}

#[test]
fn dosyalar_arasinda_iptal_sonraki_dosyayi_okumaz() {
    let cancel = CancelToken::new();
    let bytes = png(1, 1, &[2, 3, 4], ExtendedColorType::Rgb8);
    let source = Arc::new(Source {
        files: [("a".into(), bytes.clone()), ("b".into(), bytes)].into(),
        cancel_after_read: Some(cancel.clone()),
        ..Default::default()
    });
    let stage = IngestStage::new(source.clone(), IngestLimits::default());
    let ctx = context(
        vec![media("a", MediaKind::Photo), media("b", MediaKind::Photo)],
        cancel,
        Arc::new(|_| {}),
    );
    assert_eq!(stage_error(&stage, &ctx).info.code, ErrorCode::Cancelled);
    assert_eq!(source.reads.load(Ordering::Relaxed), 1);
}

#[test]
fn gercek_sifreli_dosya_deposu_kaynagi_kullanilabilir() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(FileStore::open_with_key(directory.path(), &[42; 32]).unwrap());
    let bytes = png(1, 1, &[2, 3, 4], ExtendedColorType::Rgb8);
    let id = store.put(std::io::Cursor::new(bytes)).unwrap();
    let stage = IngestStage::new(store, IngestLimits::default());
    let artifacts = stage
        .run(&simple_context(vec![media(&id, MediaKind::Photo)]))
        .unwrap();
    assert_eq!(
        artifacts.require::<IngestedPhotos>().unwrap().photos[0].rgb,
        [2, 3, 4]
    );
}

#[test]
fn hata_ayiklama_ciktisi_pikselleri_yazmaz() {
    let photo = decode_photo(
        &png(1, 1, &[17, 29, 41], ExtendedColorType::Rgb8),
        &IngestLimits::default(),
    )
    .unwrap();
    let debug = format!("{photo:?}");
    assert!(!debug.contains("[17, 29, 41]"));
}
