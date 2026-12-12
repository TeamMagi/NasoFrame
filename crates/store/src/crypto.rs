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
        let mut nonce = [0; NONCE_LEN];
        getrandom::fill(&mut nonce).map_err(|_| StoreError::RandomKey)?;
        let aad = format!("nasoframe/jobs/v1/{field}/{job_id}");
        let mut ciphertext = self
            .0
            .encrypt(
                &nonce.into(),
                Payload {
                    msg: plaintext,
                    aad: aad.as_bytes(),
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
        let (ciphertext, nonce) = envelope
            .split_last_chunk::<NONCE_LEN>()
            .ok_or(StoreError::Authentication)?;
        let aad = format!("nasoframe/jobs/v1/{field}/{job_id}");
        self.0
            .decrypt(
                nonce.into(),
                Payload {
                    msg: ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| StoreError::Authentication)
    }
}
