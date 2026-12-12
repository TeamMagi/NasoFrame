//! EXIF yönü uygulanmış görüntülerde süreç içi algılama çıktıları (ADR 0013).

/// Görüntü piksel koordinatlarında yüz kutusu; x sağa, y aşağı artar.
#[derive(Clone, Copy, PartialEq)]
pub struct FaceBox {
    /// Sol sınır, piksel.
    pub x_min: f32,
    /// Üst sınır, piksel.
    pub y_min: f32,
    /// Sağ sınır, piksel.
    pub x_max: f32,
    /// Alt sınır, piksel.
    pub y_max: f32,
}

/// BlazeFace yüz tespiti; hata ayıklama çıktısı koordinatları gizler.
#[derive(Clone, PartialEq)]
pub struct FaceDetection {
    /// Görüntüdeki yüz kutusu.
    pub bbox: FaceBox,
    /// Sırasıyla kişinin sağ/sol gözü, burun ucu, ağız, sağ/sol kulak tragusu.
    pub keypoints: [[f32; 2]; 6],
    /// Tespit olasılığı, 0..=1.
    pub score: f32,
}

impl std::fmt::Debug for FaceDetection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FaceDetection")
            .field("nokta_sayisi", &self.keypoints.len())
            .field("score", &self.score)
            .finish()
    }
}

/// MediaPipe sırasındaki 478 nokta; 468 sağ, 473 sol iris merkezidir.
#[derive(Clone, PartialEq)]
pub struct FaceLandmarks {
    /// x/y piksel; z yüz merkezine göre, x ile aynı piksel ölçeğindedir.
    pub points: Vec<[f32; 3]>,
    /// Yüz varlığı olasılığı, 0..=1.
    pub presence: f32,
}

impl std::fmt::Debug for FaceLandmarks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FaceLandmarks")
            .field("nokta_sayisi", &self.points.len())
            .field("presence", &self.presence)
            .finish()
    }
}

/// En yüksek skorlu yüz ve onun landmark çıktısı.
#[derive(Debug, Clone, PartialEq)]
pub struct PerceivedFace {
    /// Yüz tespiti.
    pub detection: FaceDetection,
    /// Yüz landmark noktaları.
    pub landmarks: FaceLandmarks,
}

/// Tek fotoğrafın algılama sonucu.
#[derive(Debug, Clone, PartialEq)]
pub struct PerceivedPhoto {
    /// Kaynak dosyanın opak kimliği.
    pub file_id: String,
    /// EXIF sonrası genişlik, piksel.
    pub width: u32,
    /// EXIF sonrası yükseklik, piksel.
    pub height: u32,
    /// Ağırlıklı NMS sonrası tespit sayısı; landmark varlığından bağımsızdır.
    pub face_count: u32,
    /// Tespit yoksa veya landmark presence < 0.5 ise boştur.
    pub face: Option<PerceivedFace>,
}

/// Girdi sırasını koruyan, serileştirilmeyen algılama ara çıktısı.
#[derive(Debug, Clone, PartialEq)]
pub struct PerceivedPhotos {
    /// Fotoğraf başına sonuçlar.
    pub photos: Vec<PerceivedPhoto>,
}
