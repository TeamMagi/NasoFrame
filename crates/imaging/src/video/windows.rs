//! Media Foundation ile bellekten video kareleri.

#![allow(unsafe_code)]

use std::{mem::ManuallyDrop, ptr, slice, sync::Arc};

use naso_contracts::{CancelToken, StageError};
use windows::{
    Win32::{
        Media::MediaFoundation::{
            IMF2DBuffer2, IMFAttributes, IMFMediaBuffer, IMFMediaType, IMFSample, IMFSourceReader,
            MF_BYTESTREAM_CONTENT_TYPE, MF_E_ATTRIBUTENOTFOUND, MF_MT_DEFAULT_STRIDE,
            MF_MT_FRAME_SIZE, MF_MT_GEOMETRIC_APERTURE, MF_MT_MAJOR_TYPE,
            MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_SUBTYPE, MF_MT_VIDEO_ROTATION, MF_PD_DURATION,
            MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING,
            MF_SOURCE_READER_FIRST_VIDEO_STREAM, MF_SOURCE_READER_MEDIASOURCE,
            MF_SOURCE_READERF_ENDOFSTREAM, MF_SOURCE_READERF_ERROR, MF_VERSION,
            MF2DBuffer_LockFlags_Read, MFCreateAttributes, MFCreateMFByteStreamOnStream,
            MFCreateMediaType, MFCreateSourceReaderFromByteStream, MFGetStrideForBitmapInfoHeader,
            MFMediaType_Video, MFSTARTUP_FULL, MFShutdown, MFStartup, MFVideoFormat_RGB32,
        },
        System::{
            Com::{
                COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
                StructuredStorage::{
                    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
                    PropVariantClear, PropVariantToInt64,
                },
            },
            Variant::VT_I8,
        },
        UI::Shell::SHCreateMemStream,
    },
    core::{GUID, Interface, w},
};

use super::{VideoFrame, Visitor, frame_bytes, invalid_video, rotate_clockwise, sample_times_ms};

const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const TICKS_PER_MS: i64 = 10_000;
const MAX_READS_PER_TARGET: usize = 512;

pub(super) fn sample(
    data: Arc<Vec<u8>>,
    count: usize,
    cancel: &CancelToken,
    emit: &mut Visitor<'_>,
) -> Result<(), StageError> {
    cancel.check()?;
    // Worker çağrıyı bloklayan iş parçacığında yapar. COM nesneleri bu kapsamda kalır.
    let _runtime = MediaFoundation::start()?;
    let (reader, clockwise) = open(&data)?;
    drop(data); // Okuyucu kendi bellek akışına sahip.
    let duration = duration_ms(&reader)?;
    let mut last_timestamp = None;

    for target in sample_times_ms(duration, count) {
        cancel.check()?;
        let Some((sample, timestamp_ms)) = read_at(&reader, target, cancel)? else {
            continue;
        };
        if last_timestamp.is_some_and(|previous| timestamp_ms <= previous) {
            continue;
        }
        let frame = copy_frame(&reader, &sample, timestamp_ms)?;
        cancel.check()?;
        emit(rotate_clockwise(frame, clockwise)?)?;
        last_timestamp = Some(timestamp_ms);
    }
    cancel.check()?;
    last_timestamp.map(|_| ()).ok_or_else(invalid_video)
}

fn open(data: &[u8]) -> Result<(IMFSourceReader, u32), StageError> {
    // SHCreateMemStream uzunluğu UINT olarak alır. Akış verinin bellekte bir kopyasını tutar.
    u32::try_from(data.len()).map_err(|_| invalid_video())?;

    // COM başlatıldı. Başlangıç dilimi yalnız akış kurulurken okunur; nesneler ve
    // öznitelikler geçerli referanslarla geçirilir, disk yolu verilmez.
    unsafe {
        let stream = SHCreateMemStream(Some(data)).ok_or_else(invalid_video)?;
        let stream = native(MFCreateMFByteStreamOnStream(&stream))?;
        if let Ok(attributes) = stream.cast::<IMFAttributes>() {
            // Windows, MOV ve MP4 için aynı MPEG-4 işleyicisini video/mp4 adıyla kaydeder.
            native(attributes.SetString(&MF_BYTESTREAM_CONTENT_TYPE, w!("video/mp4")))?;
        }
        let mut attributes = None;
        native(MFCreateAttributes(&mut attributes, 1))?;
        let attributes = attributes.ok_or_else(invalid_video)?;
        native(attributes.SetUINT32(&MF_SOURCE_READER_ENABLE_VIDEO_PROCESSING, 1))?;

        let reader = native(MFCreateSourceReaderFromByteStream(&stream, &attributes))?;
        native(reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false))?;
        native(reader.SetStreamSelection(VIDEO, true))?;
        let source_type = native(reader.GetNativeMediaType(VIDEO, 0))?;
        dimensions(&source_type)?;
        let rotation = match source_type.GetUINT32(&MF_MT_VIDEO_ROTATION) {
            Ok(value) => value,
            Err(error) if error.code() == MF_E_ATTRIBUTENOTFOUND => 0,
            Err(_) => return Err(invalid_video()),
        };
        // MF kodlanmış içeriğin saat yönünün tersine ne kadar döndüğünü bildirir.
        // Basit RGB dönüştürücü bunu uygulamaz; düzeltme aynı açıyla saat yönündedir.
        if !matches!(rotation, 0 | 90 | 180 | 270) {
            return Err(invalid_video());
        }

        let output = native(MFCreateMediaType())?;
        native(output.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video))?;
        native(output.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32))?;
        native(reader.SetCurrentMediaType(VIDEO, None, &output))?;
        Ok((reader, rotation))
    }
}

fn duration_ms(reader: &IMFSourceReader) -> Result<u64, StageError> {
    // Okuyucunun doldurduğu varyant dönüşüm başarılı olsa da olmasa da bir kez temizlenir.
    unsafe {
        let mut variant = native(
            reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION),
        )?;
        let ticks = PropVariantToInt64(&variant);
        native(PropVariantClear(&mut variant))?;
        let ticks = u64::try_from(native(ticks)?).map_err(|_| invalid_video())?;
        if ticks == 0 {
            return Err(invalid_video());
        }
        Ok(ticks.div_ceil(TICKS_PER_MS as u64))
    }
}

fn read_at(
    reader: &IMFSourceReader,
    target_ms: u64,
    cancel: &CancelToken,
) -> Result<Option<(IMFSample, u64)>, StageError> {
    let target = i64::try_from(target_ms)
        .ok()
        .and_then(|value| value.checked_mul(TICKS_PER_MS))
        .ok_or_else(invalid_video)?;
    // GUID_NULL için arama konumu, 100 ns biriminde VT_I8 türünde bir değerdir.
    if target != 0 {
        let position = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_I8,
                    Anonymous: PROPVARIANT_0_0_0 { hVal: target },
                    ..Default::default()
                }),
            },
        };
        // Eşzamanlı okuyucu konumu kopyalar. Varyant yalnız satır içi bir tamsayı taşır.
        unsafe { native(reader.SetCurrentPosition(&GUID::zeroed(), &position))? };
    }

    // Arama önceki anahtar kareye dönebilir. Harcanacak işi ve iptal gecikmesini sınırla.
    for _ in 0..MAX_READS_PER_TARGET {
        cancel.check()?;
        let (mut flags, mut timestamp, mut sample) = (0, 0, None);
        // Okuyucu eşzamanlıdır. Tüm çıktıların yaşam süresi çağrıyı kapsar.
        unsafe {
            native(reader.ReadSample(
                VIDEO,
                0,
                None,
                Some(&mut flags),
                Some(&mut timestamp),
                Some(&mut sample),
            ))?;
        }
        if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
            return Err(invalid_video());
        }
        if let Some(sample) = sample
            && timestamp >= target
        {
            return Ok(Some((sample, timestamp as u64 / TICKS_PER_MS as u64)));
        }
        if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
            break;
        }
    }
    Ok(None)
}

fn dimensions(media_type: &IMFMediaType) -> Result<(u32, u32), StageError> {
    // Genişlik ve yükseklik, geçerli medya türünün 64 bit özniteliğinde saklanır.
    let size = unsafe { native(media_type.GetUINT64(&MF_MT_FRAME_SIZE))? };
    let (width, height) = ((size >> 32) as u32, size as u32);
    frame_bytes(width, height)?;
    Ok((width, height))
}

struct DisplayArea {
    left: u32,
    top: u32,
    width: u32,
    height: u32,
}

fn display_area(media_type: &IMFMediaType, coded: (u32, u32)) -> Result<DisplayArea, StageError> {
    // H.264 çözücü boyutları hizalayabilir. Dolgu piksellerini okumamak için
    // Media Foundation'ın verdiği görünür alanı kullan.
    for key in [&MF_MT_MINIMUM_DISPLAY_APERTURE, &MF_MT_GEOMETRIC_APERTURE] {
        let (mut bytes, mut length) = ([0u8; 16], 0);
        // API yalnız 16 baytlık MFVideoArea tamponuna yazar. Uzunluk ayrıca doğrulanır.
        match unsafe { media_type.GetBlob(key, &mut bytes, Some(&mut length)) } {
            Ok(()) if length as usize == bytes.len() => {}
            Err(error) if error.code() == MF_E_ATTRIBUTENOTFOUND => continue,
            _ => return Err(invalid_video()),
        }
        let [
            xf0,
            xf1,
            x0,
            x1,
            yf0,
            yf1,
            y0,
            y1,
            w0,
            w1,
            w2,
            w3,
            h0,
            h1,
            h2,
            h3,
        ] = bytes;
        // Ofseti yukarı yuvarlamak görünür alanın içindeki ilk pikseli seçer.
        let origin = |fraction: [u8; 2], integer: [u8; 2]| {
            u32::try_from(i32::from(i16::from_le_bytes(integer)) + i32::from(fraction != [0, 0]))
                .map_err(|_| invalid_video())
        };
        let left = origin([xf0, xf1], [x0, x1])?;
        let top = origin([yf0, yf1], [y0, y1])?;
        let width =
            u32::try_from(i32::from_le_bytes([w0, w1, w2, w3])).map_err(|_| invalid_video())?;
        let height =
            u32::try_from(i32::from_le_bytes([h0, h1, h2, h3])).map_err(|_| invalid_video())?;
        if left.checked_add(width).is_none_or(|right| right > coded.0)
            || top
                .checked_add(height)
                .is_none_or(|bottom| bottom > coded.1)
        {
            return Err(invalid_video());
        }
        frame_bytes(width, height)?;
        return Ok(DisplayArea {
            left,
            top,
            width,
            height,
        });
    }
    Ok(DisplayArea {
        left: 0,
        top: 0,
        width: coded.0,
        height: coded.1,
    })
}

fn copy_frame(
    reader: &IMFSourceReader,
    sample: &IMFSample,
    timestamp_ms: u64,
) -> Result<VideoFrame, StageError> {
    // Bazı akışlar boyut değiştirebilir. Her örneğin o andaki türü doğrulanır.
    let media_type = unsafe { native(reader.GetCurrentMediaType(VIDEO))? };
    // Kaynak okuyucu RGB32 çıkışına ayarlandı. Tür değiştiyse varsayımı yeniden denetle.
    if unsafe { native(media_type.GetGUID(&MF_MT_SUBTYPE))? } != MFVideoFormat_RGB32 {
        return Err(invalid_video());
    }
    let coded = dimensions(&media_type)?;
    let area = display_area(&media_type, coded)?;
    // Örnek kilit boyunca yaşar ve geçerli COM nesnesinden tek bir tampon alınır.
    let buffer = unsafe { native(sample.ConvertToContiguousBuffer())? };
    let rgb = match buffer.cast::<IMF2DBuffer2>() {
        Ok(surface) => copy_surface(&surface, &area)?,
        Err(_) => copy_linear(&buffer, &media_type, coded, &area)?,
    };
    Ok(VideoFrame {
        width: area.width,
        height: area.height,
        timestamp_ms,
        rgb,
    })
}

fn copy_surface(surface: &IMF2DBuffer2, area: &DisplayArea) -> Result<Vec<u8>, StageError> {
    let (mut first, mut start) = (ptr::null_mut(), ptr::null_mut());
    let (mut pitch, mut length) = (0, 0);
    // Okuma kilidi geçerli bellek aralığını ve görünür ilk satırın adresini verir.
    unsafe {
        native(surface.Lock2DSize(
            MF2DBuffer_LockFlags_Read,
            &mut first,
            &mut pitch,
            &mut start,
            &mut length,
        ))?;
    }
    let _lock = BufferLock::Surface(surface);
    let top = (first as usize)
        .checked_sub(start as usize)
        .ok_or_else(invalid_video)?;
    // Kilit kapsam bitene kadar belleği geçerli tutar.
    unsafe { copy_bgrx(start, length as usize, top, pitch, area) }
}

fn copy_linear(
    buffer: &IMFMediaBuffer,
    media_type: &IMFMediaType,
    coded: (u32, u32),
    area: &DisplayArea,
) -> Result<Vec<u8>, StageError> {
    // Doğrusal kilit, ortam türünün varsayılan işaretli satır adımını kullanır.
    let pitch = unsafe {
        match media_type.GetUINT32(&MF_MT_DEFAULT_STRIDE) {
            Ok(value) => value as i32,
            Err(error) if error.code() == MF_E_ATTRIBUTENOTFOUND => native(
                MFGetStrideForBitmapInfoHeader(MFVideoFormat_RGB32.data1, coded.0),
            )?,
            Err(_) => return Err(invalid_video()),
        }
    };
    let top = if pitch < 0 {
        ((coded.1 - 1) as usize)
            .checked_mul(pitch.unsigned_abs() as usize)
            .ok_or_else(invalid_video)?
    } else {
        0
    };
    let (mut start, mut length) = (ptr::null_mut(), 0);
    // Azami kapasite yerine yalnız yazılmış tampon uzunluğu alınır.
    unsafe { native(buffer.Lock(&mut start, None, Some(&mut length)))? };
    let _lock = BufferLock::Linear(buffer);
    // Kilit kapsam bitene kadar yazılmış pikselleri geçerli tutar.
    unsafe { copy_bgrx(start, length as usize, top, pitch, area) }
}

/// `start`, Media Foundation'ın kilit boyunca geçerli tuttuğu `length` baytlık
/// RGB32 yerleşimidir. İlk üç kanal başlatılmıştır; kullanılmayan kanal ve dolgu okunmaz.
unsafe fn copy_bgrx(
    start: *const u8,
    length: usize,
    top: usize,
    pitch: i32,
    area: &DisplayArea,
) -> Result<Vec<u8>, StageError> {
    let output_len = frame_bytes(area.width, area.height)?;
    let (width, height) = (area.width as usize, area.height as usize);
    let row_len = width.checked_mul(4).ok_or_else(invalid_video)?;
    let step = pitch.unsigned_abs() as usize;
    let left = area.left as usize * 4;
    let skip = (area.top as usize)
        .checked_mul(step)
        .ok_or_else(invalid_video)?;
    let top = if pitch < 0 {
        top.checked_sub(skip)
    } else {
        top.checked_add(skip)
    }
    .ok_or_else(invalid_video)?;
    let span = (height - 1).checked_mul(step).ok_or_else(invalid_video)?;
    let bottom = if pitch < 0 {
        top.checked_sub(span)
    } else {
        top.checked_add(span)
    }
    .ok_or_else(invalid_video)?;
    if start.is_null()
        || length > isize::MAX as usize
        || step < left + row_len
        || top
            .max(bottom)
            .checked_add(left + row_len)
            .is_none_or(|end| end > length)
    {
        return Err(invalid_video());
    }

    let mut rgb = Vec::with_capacity(output_len);
    let first = top.min(bottom) + left;
    for row in 0..height {
        let storage_row = if pitch < 0 { height - 1 - row } else { row };
        let offset = first + storage_row * step;
        for column in 0..width {
            // Her pikselin BGR dilimi, yukarıda sınırları denetlenen satırın içindedir.
            let bgr = unsafe { slice::from_raw_parts(start.add(offset + column * 4), 3) };
            rgb.extend_from_slice(&[bgr[2], bgr[1], bgr[0]]);
        }
    }
    Ok(rgb)
}

enum BufferLock<'a> {
    Surface(&'a IMF2DBuffer2),
    Linear(&'a IMFMediaBuffer),
}

impl Drop for BufferLock<'_> {
    fn drop(&mut self) {
        // Koruyucu yalnız başarılı kilit sonrasında kurulur ve aynı tamponu bir kez açar.
        unsafe {
            let _ = match self {
                Self::Surface(buffer) => buffer.Unlock2D(),
                Self::Linear(buffer) => buffer.Unlock(),
            };
        }
    }
}

struct MediaFoundation;

impl MediaFoundation {
    fn start() -> Result<Self, StageError> {
        // Bu çağrı mevcut worker iş parçacığını MTA olarak başlatır. Başarılı her
        // CoInitializeEx, MF açılmasa bile aynı iş parçacığında dengelenir.
        unsafe {
            native(CoInitializeEx(None, COINIT_MULTITHREADED).ok())?;
            if MFStartup(MF_VERSION, MFSTARTUP_FULL).is_err() {
                CoUninitialize();
                return Err(invalid_video());
            }
        }
        Ok(Self)
    }
}

impl Drop for MediaFoundation {
    fn drop(&mut self) {
        // Bu koruyucu, okuyucu ve diğer COM nesnelerinden sonra, aynı iş parçacığında kapanır.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

fn native<T>(result: windows::core::Result<T>) -> Result<T, StageError> {
    result.map_err(|_| invalid_video())
}
