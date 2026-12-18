//! AVFoundation ile bellekteki videodan yönü düzeltilmiş kareler çıkarır.

#![allow(unsafe_code)]

use std::sync::Arc;

use dispatch2::DispatchQueue;
use naso_contracts::{CancelToken, StageError};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AnyThread, DefinedClass, define_class, msg_send};
use objc2_av_foundation::{
    AVAssetImageGenerator, AVAssetReferenceRestrictions, AVAssetResourceLoader,
    AVAssetResourceLoaderDelegate, AVAssetResourceLoadingRequest, AVMediaTypeVideo, AVURLAsset,
    AVURLAssetPreferPreciseDurationAndTimingKey, AVURLAssetReferenceRestrictionsKey,
};
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_core_media::CMTime;
use objc2_foundation::{
    NSData, NSDictionary, NSNumber, NSObject, NSObjectProtocol, NSString, NSURL,
};

use super::{VideoFrame, Visitor, frame_bytes, invalid_video, sample_times_ms};

const READ_CHUNK: usize = 256 * 1024;

struct MemoryVideo {
    data: Arc<Vec<u8>>,
    cancel: CancelToken,
    url: &'static str,
    content_type: &'static str,
}

define_class!(
    // NSObject alt sınıflanabilir. Değişmez ivarlar yalnız erişim kuyruğunda okunur.
    #[unsafe(super = NSObject)]
    #[name = "NasoFrameMemoryVideoLoader"]
    #[ivars = MemoryVideo]
    struct MemoryLoader;

    // NSObjectProtocol ek bir değişmez gerektirmez.
    unsafe impl NSObjectProtocol for MemoryLoader {}

    // Her istek kendi çağrısında yanıtlanır. Yükleme isteği ve veri dilimi saklanmaz.
    unsafe impl AVAssetResourceLoaderDelegate for MemoryLoader {
        // Seçicinin argümanları ve dönüş türü AVAssetResourceLoaderDelegate ile aynıdır.
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn answer(
            &self,
            _loader: &AVAssetResourceLoader,
            request: &AVAssetResourceLoadingRequest,
        ) -> bool {
            autoreleasepool(|_| self.ivars().respond(request).is_some())
        }
    }
);

impl MemoryLoader {
    fn new(video: MemoryVideo) -> Retained<Self> {
        let this = Self::alloc().set_ivars(video);
        // İvarları kurulmuş nesneyi NSObject başlatıcısına devret.
        unsafe { msg_send![super(this), init] }
    }
}

impl MemoryVideo {
    fn new(data: Arc<Vec<u8>>, cancel: CancelToken) -> Self {
        // Eski QuickTime dosyalarında `ftyp` atomu bulunmayabilir.
        let (url, content_type) = if data.get(4..8) == Some(b"ftyp")
            && data.get(8..12).is_some_and(|brand| brand != b"qt  ")
        {
            ("naso-video://input/clip.mp4", "public.mpeg-4")
        } else {
            ("naso-video://input/clip.mov", "com.apple.quicktime-movie")
        };
        Self {
            data,
            cancel,
            url,
            content_type,
        }
    }

    fn respond(&self, request: &AVAssetResourceLoadingRequest) -> Option<()> {
        // AVFoundation isteği ilgili seri kuyrukta ödünç verir. Yalnız bu
        // isteğin sahip olduğu içerik bilgisi ve veri isteği değiştirilir.
        unsafe {
            if self.cancel.is_stopped() || request.isCancelled() {
                return None;
            }
            let url = request.request().URL()?.absoluteString()?;
            if !url.isEqualToString(&NSString::from_str(self.url)) {
                return None;
            }

            if let Some(info) = request.contentInformationRequest() {
                let kind = NSString::from_str(self.content_type);
                if info
                    .allowedContentTypes()
                    .is_some_and(|types| !types.is_empty() && !types.containsObject(&kind))
                {
                    return None;
                }
                info.setContentType(Some(&kind));
                info.setContentLength(i64::try_from(self.data.len()).ok()?);
                info.setByteRangeAccessSupported(true);
            }

            if let Some(read) = request.dataRequest() {
                let requested = usize::try_from(read.requestedOffset()).ok()?;
                let current = usize::try_from(read.currentOffset()).ok()?.max(requested);
                let end = if read.requestsAllDataToEndOfResource() {
                    self.data.len()
                } else {
                    let length = usize::try_from(read.requestedLength()).ok()?;
                    requested.checked_add(length)?.min(self.data.len())
                };
                for chunk in self.data.get(current..end)?.chunks(READ_CHUNK) {
                    if self.cancel.is_stopped() || request.isCancelled() {
                        return None;
                    }
                    // NSData kendi kopyasını tutar. Rust dilimi FFI çağrısını aşmaz.
                    read.respondWithData(&NSData::with_bytes(chunk));
                }
            }

            if self.cancel.is_stopped() || request.isCancelled() {
                return None;
            }
            request.finishLoading();
        }
        Some(())
    }
}

struct LoaderRegistration<'a>(&'a AVAssetResourceLoader);

impl Drop for LoaderRegistration<'_> {
    fn drop(&mut self) {
        // Nesneler bu kapsamın sonuna kadar tutulur. Temsilciyi kaldırmak için
        // yeni bir kuyruk veya temsilci verilmez.
        unsafe { self.0.setDelegate_queue(None, None) };
    }
}

pub(super) fn sample(
    data: Arc<Vec<u8>>,
    count: usize,
    cancel: &CancelToken,
    emit: &mut Visitor<'_>,
) -> Result<(), StageError> {
    autoreleasepool(|_| {
        cancel.check()?;
        let source = MemoryVideo::new(data, cancel.clone());
        let url =
            NSURL::URLWithString(&NSString::from_str(source.url)).ok_or_else(invalid_video)?;
        let delegate = MemoryLoader::new(source);
        let queue = DispatchQueue::new("net.nasoframe.video-loader", None);
        let restrictions =
            NSNumber::numberWithUnsignedInteger(AVAssetReferenceRestrictions::ForbidAll.bits());
        let precise = NSNumber::numberWithBool(true);
        // Sözlük yalnız AVURLAsset'in tanımladığı anahtarları ve NSNumber
        // değerlerini içerir. Dış dosya ve ağ başvurularına izin verilmez.
        let asset = unsafe {
            let options = NSDictionary::<NSString, AnyObject>::from_slices(
                &[
                    AVURLAssetReferenceRestrictionsKey,
                    AVURLAssetPreferPreciseDurationAndTimingKey,
                ],
                &[&restrictions, &precise],
            );
            AVURLAsset::URLAssetWithURL_options(&url, Some(&options))
        };
        // AVFoundation temsilciyi zayıf tutar. Bu kapsam iki nesneyi de saklar
        // ve temsilci çağrılarının ayrı bir seri kuyrukta yapılmasını sağlar.
        let loader = unsafe { asset.resourceLoader() };
        unsafe {
            loader.setDelegate_queue(Some(ProtocolObject::from_ref(&*delegate)), Some(&queue))
        };
        let _registration = LoaderRegistration(&loader);

        sample_asset(&asset, count, cancel, emit)
    })
}

#[allow(deprecated)] // Senkron AVFoundation çağrıları işçi iş parçacığında çalışır.
fn sample_asset(
    asset: &AVURLAsset,
    count: usize,
    cancel: &CancelToken,
    emit: &mut Visitor<'_>,
) -> Result<(), StageError> {
    // Asset yalnız bu işçi tarafından kullanılır. Temsilci hazır ve ayrı
    // kuyruktadır. Kaynak boyutu doğrulanmadan görüntü oluşturulmaz.
    let tracks = unsafe { asset.tracksWithMediaType(AVMediaTypeVideo.ok_or_else(invalid_video)?) };
    cancel.check()?;
    if tracks.is_empty() {
        return Err(invalid_video());
    }
    for index in 0..tracks.len() {
        let size = unsafe { tracks.objectAtIndex(index).naturalSize() };
        cancel.check()?;
        if !size.width.is_finite() || !size.height.is_finite() {
            return Err(invalid_video());
        }
        frame_bytes(size.width.ceil() as u32, size.height.ceil() as u32)?;
    }

    let duration = millis(unsafe { asset.duration() });
    cancel.check()?;
    let duration = duration
        .filter(|value| *value > 0)
        .ok_or_else(invalid_video)?;
    let generator = unsafe {
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize::new(4096.0, 4096.0));
        let zero = CMTime::new(0, 1000);
        generator.setRequestedTimeToleranceBefore(zero);
        generator.setRequestedTimeToleranceAfter(zero);
        generator
    };

    let mut previous = None;
    for time in sample_times_ms(duration, count) {
        cancel.check()?;
        let time = i64::try_from(time).map_err(|_| invalid_video())?;
        // `actual` bu senkron çağrı boyunca geçerli ve yazılabilir bir CMTime'dır.
        let mut actual = unsafe { CMTime::new(0, 1000) };
        let image = unsafe {
            generator.copyCGImageAtTime_actualTime_error(CMTime::new(time, 1000), &mut actual)
        };
        cancel.check()?;
        if let (Ok(image), Some(timestamp_ms)) = (image, millis(actual))
            && previous.is_none_or(|prior| prior < timestamp_ms)
        {
            let frame = into_frame(&image, timestamp_ms)?;
            cancel.check()?;
            emit(frame)?;
            previous = Some(timestamp_ms);
        }
    }

    previous.map(|_| ()).ok_or_else(invalid_video)
}

fn millis(time: CMTime) -> Option<u64> {
    // CMTime, CoreMedia'dan veya denetlenen CMTime kurucusundan alınır.
    let value = unsafe { time.seconds() } * 1000.0;
    (0.0..i64::MAX as f64)
        .contains(&value)
        .then_some(value.round() as u64)
}

fn into_frame(image: &CGImage, timestamp_ms: u64) -> Result<VideoFrame, StageError> {
    let width = CGImage::width(Some(image));
    let height = CGImage::height(Some(image));
    let out_width = u32::try_from(width).map_err(|_| invalid_video())?;
    let out_height = u32::try_from(height).map_err(|_| invalid_video())?;
    let rgb_len = frame_bytes(out_width, out_height)?;
    let row_bytes = width.checked_mul(4).ok_or_else(invalid_video)?;
    let mut bitmap = vec![0_u8; row_bytes.checked_mul(height).ok_or_else(invalid_video)?];
    // Ad, CoreGraphics'in sabit sRGB renk uzayı tanımlayıcısıdır.
    let space =
        CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB })).ok_or_else(invalid_video)?;
    // `[R, G, B, x]` biçimindeki hedef, belirtilen satır adımı ve yükseklik
    // kadar yazılabilir. Bağlam bırakılana kadar tampon taşınmaz ya da okunmaz.
    let context = unsafe {
        CGBitmapContextCreate(
            bitmap.as_mut_ptr().cast(),
            width,
            height,
            8,
            row_bytes,
            Some(&space),
            CGImageAlphaInfo::NoneSkipLast.0 | CGImageByteOrderInfo::Order32Big.0,
        )
    }
    .ok_or_else(invalid_video)?;
    CGContext::draw_image(
        Some(&context),
        CGRect::new(
            CGPoint::ZERO,
            CGSize::new(f64::from(out_width), f64::from(out_height)),
        ),
        Some(image),
    );
    drop(context);

    let mut rgb = Vec::with_capacity(rgb_len);
    for pixel in bitmap.chunks_exact(4) {
        rgb.extend_from_slice(&pixel[..3]);
    }
    Ok(VideoFrame {
        timestamp_ms,
        width: out_width,
        height: out_height,
        rgb,
    })
}
