use std::{io::Cursor, panic::catch_unwind};

use image::{DynamicImage, GenericImageView, ImageDecoder, ImageFormat, ImageReader, Limits};
use naso_contracts::{
    ErrorCode, ErrorInfo, FrameSource, IngestedPhoto, Intrinsics, IntrinsicsSource, PhotoInfo,
    StageError, StageKind,
};

/// Girdi ve çözülmüş RGB çıktıları için iş başına kaynak sınırları.
#[derive(Debug, Clone)]
pub struct IngestLimits {
    /// Tek dosyanın azami sıkıştırılmış uzunluğu; bayt.
    pub max_file_bytes: u64,
    /// Görüntünün herhangi bir kenarının azami uzunluğu; piksel.
    pub max_dimension: u32,
    /// Tek fotoğrafın azami piksel sayısı.
    pub max_pixels: u64,
    /// Fotoğraf ve videoların toplam azami sayısı.
    pub max_media: usize,
    /// İşte tutulan çözülmüş RGB8 çıktılarının toplam azami uzunluğu; bayt.
    pub max_total_rgb_bytes: u64,
}

impl Default for IngestLimits {
    fn default() -> Self {
        Self {
            max_file_bytes: 50 * 1024 * 1024,
            max_dimension: 16_384,
            max_pixels: 64_000_000,
            max_media: 32,
            max_total_rgb_bytes: 1536 * 1024 * 1024,
        }
    }
}

pub(crate) fn error(code: ErrorCode, message: &str) -> StageError {
    StageError {
        info: ErrorInfo {
            code,
            message: message.into(),
            stage: Some(StageKind::Ingest),
            file_id: None,
            view: None,
            retryable: code == ErrorCode::Internal,
        },
        detail: None,
    }
}

fn invalid(message: &str) -> StageError {
    error(ErrorCode::InvalidInput, message)
}

fn broken() -> StageError {
    invalid("Görüntü bozuk veya eksik; yeniden aktarın.")
}

/// JPEG/PNG baytlarını yönü düzeltilmiş RGB8 fotoğrafa dönüştürür.
///
/// Dosya kimliği boştur; istenen görünümü ve kimliği ingest aşaması ekler.
/// Saydam pikseller beyaz zeminle birleştirilir. EXIF'ten yalnız yön ve
/// 35 mm eşdeğeri odak uzaklığı kullanılır; diğer alanlar çıktıya taşınmaz.
/// Çözücü panikleri girdi hatasına çevrilir; bellek tükenmesi paniği garanti edilmez.
pub fn decode_photo(bytes: &[u8], limits: &IngestLimits) -> Result<IngestedPhoto, StageError> {
    decode_with_budget(bytes, limits, limits.max_total_rgb_bytes)
}

pub(crate) fn decode_with_budget(
    bytes: &[u8],
    limits: &IngestLimits,
    remaining_rgb_bytes: u64,
) -> Result<IngestedPhoto, StageError> {
    catch_unwind(|| decode_inner(bytes, limits, remaining_rgb_bytes))
        .unwrap_or_else(|_| Err(broken()))
}

fn check_dimensions(
    width: u32,
    height: u32,
    limits: &IngestLimits,
    remaining: u64,
) -> Result<usize, StageError> {
    let pixels = u64::from(width) * u64::from(height);
    let length = pixels.checked_mul(3).ok_or_else(broken)?;
    if width == 0
        || height == 0
        || width > limits.max_dimension
        || height > limits.max_dimension
        || pixels > limits.max_pixels
        || length > remaining
    {
        return Err(invalid(
            "Görüntü boyutu veya çözülmüş toplam boyut sınırı aşıldı.",
        ));
    }
    usize::try_from(length).map_err(|_| invalid("Görüntü belleğe sığmıyor."))
}

fn decode_inner(
    bytes: &[u8],
    limits: &IngestLimits,
    remaining: u64,
) -> Result<IngestedPhoto, StageError> {
    if bytes.len() as u64 > limits.max_file_bytes {
        return Err(invalid("Dosya boyutu sınırı aşıldı."));
    }
    let format = match image::guess_format(bytes) {
        Ok(format @ (ImageFormat::Jpeg | ImageFormat::Png)) => format,
        _ => {
            return Err(invalid(
                "Görüntü biçimi desteklenmiyor; JPEG olarak aktarın.",
            ));
        }
    };

    // PNG başlığı, çözücünün yardımcı veri parçalarını okumasından önce denetlenir.
    if format == ImageFormat::Png {
        if bytes.len() < 33 || &bytes[8..16] != b"\0\0\0\rIHDR" {
            return Err(broken());
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into().map_err(|_| broken())?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().map_err(|_| broken())?);
        check_dimensions(width, height, limits, remaining)?;
        check_png_envelope(bytes)?;
    } else if !jpeg_is_complete(bytes) {
        // JPEG çözücüsü eksik son işaretini tolere edebildiğinden ayrıca doğrulanır.
        return Err(broken());
    }

    let mut decoder_limits = Limits::default();
    decoder_limits.max_image_width = Some(limits.max_dimension);
    decoder_limits.max_image_height = Some(limits.max_dimension);
    // En geniş desteklenen piksel RGBA16'dır. Bu çözücü bütçesi geçicidir;
    // iş toplamı yalnız kalıcı RGB8 çıktıları üzerinden ayrıca denetlenir.
    decoder_limits.max_alloc = Some(limits.max_pixels.saturating_mul(8).max(1024 * 1024));
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    reader.limits(decoder_limits);
    let decoder = reader.into_decoder().map_err(|_| broken())?;
    let (width, height) = decoder.dimensions();
    let length = check_dimensions(width, height, limits, remaining)?;
    let (orientation, focal) = read_exif(bytes);
    let image = DynamicImage::from_decoder(decoder).map_err(|_| broken())?;
    let (out_width, out_height) = if orientation >= 5 {
        (height, width)
    } else {
        (width, height)
    };
    let mut rgb = Vec::new();
    rgb.try_reserve_exact(length)
        .map_err(|_| invalid("Görüntü için yeterli bellek yok."))?;
    rgb.resize(length, 0);
    for (x, y, pixel) in image.pixels() {
        let (ox, oy) = match orientation {
            2 => (width - 1 - x, y),
            3 => (width - 1 - x, height - 1 - y),
            4 => (x, height - 1 - y),
            5 => (y, x),
            6 => (height - 1 - y, x),
            7 => (height - 1 - y, width - 1 - x),
            8 => (y, width - 1 - x),
            _ => (x, y),
        };
        let index = ((u64::from(oy) * u64::from(out_width) + u64::from(ox)) * 3) as usize;
        let alpha = u32::from(pixel[3]);
        for (target, &value) in rgb[index..index + 3].iter_mut().zip(&pixel.0[..3]) {
            *target = ((u32::from(value) * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        }
    }
    let intrinsics = focal.map(|focal| {
        let focal_px =
            f64::from(focal) * f64::from(out_width).hypot(f64::from(out_height)) / 43.2666;
        Intrinsics {
            fx: focal_px,
            fy: focal_px,
            cx: f64::from(out_width) / 2.0,
            cy: f64::from(out_height) / 2.0,
        }
    });
    Ok(IngestedPhoto {
        info: PhotoInfo {
            file_id: String::new(),
            source: FrameSource::Photo,
            width: out_width,
            height: out_height,
            exif_orientation: orientation,
            intrinsics_source: intrinsics.as_ref().map(|_| IntrinsicsSource::Exif),
            intrinsics,
            requested_view: None,
            detected_view: None,
            yaw_deg: None,
            pitch_deg: None,
            roll_deg: None,
        },
        rgb,
    })
}

fn read_exif(bytes: &[u8]) -> (u8, Option<u32>) {
    // Bozuk EXIF görseli geçersiz kılmaz; ayrıştırıcı panikleri de varsayılana döner.
    catch_unwind(|| {
        let Ok(exif) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else {
            return (1, None);
        };
        let orientation = exif
            .get_field(exif::Tag::Orientation, exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0))
            .filter(|value| (1..=8).contains(value))
            .unwrap_or(1) as u8;
        let focal = exif
            .get_field(exif::Tag::FocalLengthIn35mmFilm, exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0))
            .filter(|value| *value > 0);
        (orientation, focal)
    })
    .unwrap_or((1, None))
}

// İlk görüntünün son işaretine (EOI) ulaşıldığını denetler. Sonrasındaki ek veri (ör.
// telefonların hareketli fotoğraf ekleri) kabul edilir. Bölümler uzunluklarıyla atlandığı
// için EXIF küçük resminin son işareti kesik bir dosyayı tamam saydırmaz.
fn jpeg_is_complete(bytes: &[u8]) -> bool {
    let mut position = 2; // SOI
    loop {
        if bytes.get(position) != Some(&0xff) {
            return false;
        }
        while bytes.get(position) == Some(&0xff) {
            position += 1;
        }
        let Some(&marker) = bytes.get(position) else {
            return false;
        };
        position += 1;
        match marker {
            0xd9 => return true,
            0x00 | 0xd8 => return false,
            // Uzunluk taşımayan işaretler.
            0x01 | 0xd0..=0xd7 => continue,
            _ => {}
        }
        let Some(&[high, low]) = bytes.get(position..position + 2) else {
            return false;
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        if length < 2 || bytes.len() - position < length {
            return false;
        }
        position += length;
        if marker == 0xda {
            // Tarama verisi: doldurma ve yeniden başlatma dışındaki ilk işarete kadar atlanır.
            let next = bytes[position..]
                .windows(2)
                .position(|pair| pair[0] == 0xff && !matches!(pair[1], 0x00 | 0xd0..=0xd7 | 0xff));
            let Some(offset) = next else {
                return false;
            };
            position += offset;
        }
    }
}

fn check_png_envelope(bytes: &[u8]) -> Result<(), StageError> {
    let mut offset = 8_usize;
    while let Some(header) = bytes.get(offset..).and_then(|tail| tail.get(..8)) {
        let length = u32::from_be_bytes(header[..4].try_into().map_err(|_| broken())?) as usize;
        let end = offset
            .checked_add(12)
            .and_then(|value| value.checked_add(length))
            .filter(|end| *end <= bytes.len())
            .ok_or_else(broken)?;
        // Piksel çözücüsü IDAT sonrasında dönerek IEND ve sonraki yardımcı
        // parçaları okumayabilir; bütün parçaların CRC'si ayrıca doğrulanır.
        let expected = u32::from_be_bytes(bytes[end - 4..end].try_into().map_err(|_| broken())?);
        if png_crc32(&bytes[offset + 4..end - 4]) != expected {
            return Err(broken());
        }
        if &header[4..8] == b"IEND" {
            return if length == 0 && end == bytes.len() {
                Ok(())
            } else {
                Err(broken())
            };
        }
        offset = end;
    }
    Err(broken())
}

// PNG'nin IEEE CRC-32 tablosu; yeni bağımlılık ve çalışma zamanı tahsisi gerektirmez.
const PNG_CRC_TABLE: [u32; 256] = {
    let mut table = [0; 256];
    let mut index = 0;
    while index < 256 {
        let mut value = index as u32;
        let mut bit = 0;
        while bit < 8 {
            value = (value >> 1) ^ (0xedb8_8320 & 0_u32.wrapping_sub(value & 1));
            bit += 1;
        }
        table[index] = value;
        index += 1;
    }
    table
};

fn png_crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for &byte in bytes {
        crc = (crc >> 8) ^ PNG_CRC_TABLE[usize::from((crc as u8) ^ byte)];
    }
    !crc
}
