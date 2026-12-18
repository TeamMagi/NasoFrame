use std::sync::Arc;

use naso_contracts::{
    Artifacts, ErrorCode, IngestedPhotos, MediaInput, MediaKind, Stage, StageContext, StageError,
    StageKind,
};
use naso_store::{FileStore, StoreError};

use crate::{
    IngestLimits,
    decode::{decode_with_budget, error},
};

/// Kimlik ile erişilen medyanın boyut ve içerik kaynağı.
///
/// Bilinmeyen kimlik `StoreError::NotFound`, depo erişim sorunları diğer
/// `StoreError` türleriyle bildirilir. `size` sıkıştırılmış düz metin uzunluğudur.
pub trait MediaSource: Send + Sync {
    /// İçeriği okumadan dosyanın uzunluğunu bayt olarak getirir.
    fn size(&self, id: &str) -> Result<u64, StoreError>;
    /// Dosyanın doğrulanmış düz metin baytlarını getirir.
    fn read(&self, id: &str) -> Result<Vec<u8>, StoreError>;
}

impl MediaSource for FileStore {
    fn size(&self, id: &str) -> Result<u64, StoreError> {
        FileStore::size(self, id)
    }

    fn read(&self, id: &str) -> Result<Vec<u8>, StoreError> {
        FileStore::read(self, id)
    }
}

/// Fotoğrafları güvenli çözümleyip videoları kare seçimine bırakan CPU aşaması.
pub struct IngestStage {
    source: Arc<dyn MediaSource>,
    limits: IngestLimits,
}

impl IngestStage {
    /// Depo soyutlaması ve iş başına kaynak sınırlarıyla aşama oluşturur.
    pub fn new(source: Arc<dyn MediaSource>, limits: IngestLimits) -> Self {
        Self { source, limits }
    }
}

fn attach(mut error: StageError, media: &MediaInput) -> StageError {
    error.info.stage = Some(StageKind::Ingest);
    error.info.file_id = Some(media.file_id.clone());
    error.info.view = media.view;
    error
}

fn store_error(value: StoreError) -> StageError {
    if matches!(value, StoreError::NotFound) {
        error(ErrorCode::NotFound, "Medya dosyası bulunamadı.")
    } else {
        error(
            ErrorCode::Internal,
            "Medya deposuna erişilemedi; yeniden deneyin.",
        )
    }
}

fn check_cancel(ctx: &StageContext, media: Option<&MediaInput>) -> Result<(), StageError> {
    ctx.cancel().check().map_err(|mut failure| {
        failure.info.stage = Some(StageKind::Ingest);
        match media {
            Some(input) => attach(failure, input),
            None => failure,
        }
    })
}

impl Stage for IngestStage {
    fn kind(&self) -> StageKind {
        StageKind::Ingest
    }

    fn name(&self) -> &'static str {
        "Girdi alımı"
    }

    fn run(&self, ctx: &StageContext) -> Result<Artifacts, StageError> {
        let media = &ctx.request().media;
        check_cancel(ctx, media.first())?;
        if media.len() > self.limits.max_media {
            let failure = error(
                ErrorCode::InvalidInput,
                "İş başına medya sayısı sınırı aşıldı.",
            );
            return Err(attach(failure, &media[self.limits.max_media]));
        }
        let mut output = IngestedPhotos {
            photos: Vec::new(),
            videos: Vec::new(),
        };
        let mut remaining = self.limits.max_total_rgb_bytes;
        for (index, input) in media.iter().enumerate() {
            ctx.cancel().check().map_err(|err| attach(err, input))?;
            ctx.report_progress(index as f32 / media.len() as f32);
            ctx.cancel().check().map_err(|err| attach(err, input))?;
            let mut process = || -> Result<(), StageError> {
                if input.kind == MediaKind::Video {
                    output.videos.push(input.clone());
                    return Ok(());
                }
                let size = self.source.size(&input.file_id).map_err(store_error)?;
                if size > self.limits.max_file_bytes {
                    return Err(error(
                        ErrorCode::InvalidInput,
                        "Dosya boyutu sınırı aşıldı.",
                    ));
                }
                let bytes = self.source.read(&input.file_id).map_err(store_error)?;
                ctx.cancel().check()?;
                let mut photo = decode_with_budget(&bytes, &self.limits, remaining)?;
                ctx.cancel().check()?;
                remaining -= photo.rgb.len() as u64;
                photo.info.file_id.clone_from(&input.file_id);
                photo.info.requested_view = input.view;
                output.photos.push(photo);
                Ok(())
            };
            process().map_err(|err| attach(err, input))?;
        }
        check_cancel(ctx, media.last())?;
        // İşin tamamına ait hata: tek bir dosyaya bağlanmaz.
        if output.photos.is_empty() && output.videos.is_empty() {
            return Err(error(
                ErrorCode::InvalidInput,
                "İş en az bir fotoğraf veya video içermelidir.",
            ));
        }
        let mut artifacts = Artifacts::new();
        artifacts.insert(output)?;
        ctx.report_progress(1.0);
        Ok(artifacts)
    }
}
