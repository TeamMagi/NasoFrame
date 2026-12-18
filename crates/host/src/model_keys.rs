//! Bloklayan model yükleyicisini süreç içi lisans tutamacına bağlar.

use naso_api::LicenseHandle;
use naso_contracts::PackageIdentity;
use naso_license::{ManagerError, ModelKeyLease};
use naso_perceive::{Error, ModelKeyAccess};

/// Anahtar erişimi yalnız bloklayan iş parçacığından (spawn_blocking) çağrılır.
pub struct HostModelKeys {
    license: Option<LicenseHandle>,
    runtime: tokio::runtime::Handle,
}

impl HostModelKeys {
    /// Süreç içi lisans tutamacını ve onu çalıştıran Tokio tutamacını saklar.
    pub fn new(license: Option<LicenseHandle>, runtime: tokio::runtime::Handle) -> Self {
        Self { license, runtime }
    }
}

impl ModelKeyAccess for HostModelKeys {
    fn acquire(&self, id: &PackageIdentity) -> Result<ModelKeyLease, Error> {
        let license = self.license.as_ref().ok_or(Error::KeyUnavailable)?;
        self.runtime
            .block_on(license.model_key(id.clone()))
            .map_err(map_manager_error)
    }
}

fn map_manager_error(error: ManagerError) -> Error {
    match error {
        ManagerError::ModelKeyDenied => Error::LicenseDenied,
        _ => Error::KeyUnavailable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_errors_have_fixed_safe_mapping() {
        assert_eq!(
            map_manager_error(ManagerError::ModelKeyDenied),
            Error::LicenseDenied
        );
        for error in [
            ManagerError::ModelKeyUnavailable,
            ManagerError::Missing,
            ManagerError::TokenRejected(naso_license::LicenseState::Expired),
            ManagerError::Http(403),
            ManagerError::Transport,
            ManagerError::Storage,
            ManagerError::InvalidRecord,
            ManagerError::InvalidServerKey,
            ManagerError::RandomUnavailable,
            ManagerError::InvalidResponse,
            ManagerError::AlreadyActive,
        ] {
            assert_eq!(map_manager_error(error), Error::KeyUnavailable);
        }
    }

    #[tokio::test]
    async fn missing_license_needs_no_runtime_bridge() {
        let access = HostModelKeys::new(None, tokio::runtime::Handle::current());
        let id = PackageIdentity {
            name: "sentetik".into(),
            version: "1".into(),
            key_id: "11".repeat(16),
            cipher_sha256: None,
        };
        assert!(matches!(access.acquire(&id), Err(Error::KeyUnavailable)));
    }
}
