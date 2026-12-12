use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};

use crate::StoreError;

const NONCE_LEN: usize = 24;

pub(super) struct RecordCipher(XChaCha20Poly1305);

impl RecordCipher {
    pub(super) fn new(key: &[u8; 32]) -> Self {
        Self(XChaCha20Poly1305::new(key.into()))
    }

    pub(super) fn seal(
        &self,
        field: &str,
        job_id: &str,
        plaintext: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        self.seal_aad(
            format!("nasoframe/jobs/v1/{field}/{job_id}").as_bytes(),
            plaintext,
        )
    }

    /// Veriyi verilen bağlamla şifreler ve rastgele nonce'u sona ekler.
    pub(super) fn seal_aad(&self, aad: &[u8], plaintext: &[u8]) -> Result<Vec<u8>, StoreError> {
        let mut nonce = [0; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| StoreError::RandomKey)?;
        let mut ciphertext = self
            .0
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| StoreError::Encryption)?;
        ciphertext.extend_from_slice(&nonce);
        Ok(ciphertext)
    }

    pub(super) fn open(
        &self,
        field: &str,
        job_id: &str,
        envelope: &[u8],
    ) -> Result<Vec<u8>, StoreError> {
        self.open_aad(
            format!("nasoframe/jobs/v1/{field}/{job_id}").as_bytes(),
            envelope,
        )
    }

    /// Sonda nonce taşıyan kaydı verilen bağlamla doğrular ve çözer.
    pub(super) fn open_aad(&self, aad: &[u8], envelope: &[u8]) -> Result<Vec<u8>, StoreError> {
        let (ciphertext, nonce) = envelope
            .split_last_chunk::<NONCE_LEN>()
            .ok_or(StoreError::Authentication)?;
        self.0
            .decrypt(
                nonce.into(),
                Payload {
                    msg: ciphertext,
                    aad,
                },
            )
            .map_err(|_| StoreError::Authentication)
    }
}
