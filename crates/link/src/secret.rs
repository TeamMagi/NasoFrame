//! Rastgele gizli değerler ve özetleri.

use data_encoding::HEXLOWER;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::LinkError;

/// İşletim sisteminden `N` rastgele bayt alır ve küçük harfli onaltılık yazar.
pub(crate) fn random_hex<const N: usize>() -> Result<String, LinkError> {
    let mut bytes = Zeroizing::new([0; N]);
    getrandom::fill(&mut bytes[..]).map_err(|_| LinkError::Crypto)?;
    Ok(HEXLOWER.encode(&bytes[..]))
}

pub(crate) fn sha256(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
