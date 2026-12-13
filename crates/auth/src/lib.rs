//! Yerel kimlik doğrulama; HTTP katmanından bağımsız parola, rol ve oturum yönetimi.

mod password;
mod service;
mod totp;

pub use service::{AuthService, Clock, SystemClock};

use zeroize::Zeroizing;

/// Kullanıcının yerel yetki rolü.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Tüm yönetim işlemlerini yapabilen klinik yöneticisi.
    Admin,
    /// İşleri ve yüklemeleri silebilen hekim.
    Doctor,
    /// İş oluşturabilen, okuyabilen ve iptal edebilen asistan.
    Assistant,
}

impl Role {
    /// Rolün ADR 0016 ve ADR 0017 kapsamındaki yetkisini döndürür.
    pub fn allows(self, permission: Permission) -> bool {
        match permission {
            Permission::ManageUsers
            | Permission::ManageLicense
            | Permission::ManageDevices
            | Permission::ViewAudit => self == Self::Admin,
            Permission::DeleteJob
            | Permission::DeleteUpload
            | Permission::DeletePatient
            | Permission::ExportPatient => self != Self::Assistant,
            Permission::CreateJob
            | Permission::ViewJob
            | Permission::CancelJob
            | Permission::ViewPatient
            | Permission::ManagePatient => true,
        }
    }

    /// Kalıcı kayıtta kullanılan rol adını döndürür.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Doctor => "doctor",
            Self::Assistant => "assistant",
        }
    }

    /// Rol adını ([`Self::as_str`] biçimi) çözer; bilinmeyen adda boş döner.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "admin" => Some(Self::Admin),
            "doctor" => Some(Self::Doctor),
            "assistant" => Some(Self::Assistant),
            _ => None,
        }
    }
}

/// ADR 0016 ve ADR 0017 tarafından tanımlanan uygulama izinleri.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    /// Hasta görme.
    ViewPatient,
    /// Hasta ve rıza yönetimi.
    ManagePatient,
    /// Hasta silme.
    DeletePatient,
    /// Hasta dışa verme.
    ExportPatient,
    /// Denetim kaydını görme.
    ViewAudit,
    /// Kullanıcı yönetimi.
    ManageUsers,
    /// Lisans yönetimi.
    ManageLicense,
    /// Cihaz eşleştirme yönetimi.
    ManageDevices,
    /// İş silme.
    DeleteJob,
    /// Yükleme silme.
    DeleteUpload,
    /// İş oluşturma.
    CreateJob,
    /// İş görme.
    ViewJob,
    /// İş iptali.
    CancelJob,
}

/// Gizli alan içermeyen güncel kullanıcı görünümü.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    /// Kalıcı rastgele kullanıcı kimliği.
    pub id: String,
    /// Kullanıcının giriş adı.
    pub username: String,
    /// Arayüzde görünen ad.
    pub display_name: String,
    /// Güncel rol.
    pub role: Role,
    /// İkinci etken etkinliği.
    pub totp_enabled: bool,
    /// Hesabın devre dışı oluşu.
    pub disabled: bool,
}

/// Debug çıktısı gizlenen ve bırakılırken sıfırlanan gizli metin.
pub struct Secret(Zeroizing<String>);

impl Secret {
    pub(crate) fn new(value: String) -> Self {
        Self(Zeroizing::new(value))
    }

    /// Sırrı yalnız taşıma veya kullanıcıya bir kez gösterme için açar.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Secret([gizli])")
    }
}

/// Onay bekleyen TOTP kurulum bilgileri; URI de sır içerir.
#[derive(Debug)]
pub struct TotpSetup {
    /// Base32 kodlu kurulum sırrı.
    pub secret: Secret,
    /// Kimlik doğrulayıcı uygulamalarına aktarılabilen URI.
    pub uri: Secret,
}

/// Gizli bilgi taşımayan kimlik doğrulama hataları.
#[derive(Debug, thiserror::Error)]
pub enum AuthError {
    /// Kullanıcı, parola, ikinci etken veya oturum geçersiz.
    #[error("Kimlik doğrulanamadı.")]
    Unauthorized,
    /// Parola doğru, hesapta TOTP açık ve kod hiç verilmedi; hatalı deneme sayılmaz.
    #[error("İkinci doğrulama kodu gerekli.")]
    SecondFactorRequired,
    /// Güncel rol işleme izin vermiyor.
    #[error("Bu işlem için yetki yok.")]
    Forbidden,
    /// Girdi veya parola ilkesi geçersiz.
    #[error("Geçersiz kullanıcı bilgisi.")]
    InvalidInput,
    /// Kurulum tamamlanmış veya kayıt mevcut durumla çelişiyor.
    #[error("İşlem mevcut kullanıcı durumuyla çelişiyor.")]
    Conflict,
    /// Son etkin yönetici korunuyor.
    #[error("Son etkin yönetici kaldırılamaz.")]
    LastAdmin,
    /// Verilen kimlikte kullanıcı yok.
    #[error("Kullanıcı bulunamadı.")]
    NotFound,
    /// Kriptografik işlem veya saat kullanılamıyor.
    #[error("Kimlik doğrulama işlemi tamamlanamadı.")]
    Crypto,
    /// Şifreli depo işlemi tamamlanamadı.
    #[error(transparent)]
    Store(#[from] naso_store::StoreError),
}

#[cfg(test)]
mod tests;
