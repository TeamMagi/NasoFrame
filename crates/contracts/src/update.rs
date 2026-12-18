use serde::{Deserialize, Serialize};

/// Model güncellemesi ve çökme bildirimi sözleşmelerinin sürümü.
pub const UPDATE_SCHEMA_VERSION: u32 = 1;

/// Uygulama ve model paketlerinin yayımlandığı kanal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateChannel {
    /// Normal sürümler.
    #[default]
    Stable,
    /// Açıkça seçilen deneme sürümleri.
    Beta,
}

impl UpdateChannel {
    /// Sunucu yollarındaki sabit kanal adı.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Beta => "beta",
        }
    }
}

/// Birlikte etkinleştirilen iki algılama paketinin imzalı manifest sürümleri.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelVersions {
    /// `face_detector` sürümü.
    pub detector: String,
    /// `face_landmarker` sürümü.
    pub landmarker: String,
}

/// Kanalın güncel algılama paketi çifti.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelUpdateNotice {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// İndirilecek imzalı paketler.
    pub versions: ModelVersions,
}

/// Kullanıcının açıkça gönderdiği asgari beklenmeyen kapanış bilgisi.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CrashReport {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// Kapanan masaüstü uygulamasının sürümü.
    pub app_version: String,
    /// İşletim sistemi adı.
    pub platform: String,
}
