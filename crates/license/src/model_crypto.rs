use std::io::{Read, Write};

use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::AeadInOut};
use naso_contracts::PackageIdentity;
use zeroize::Zeroizing;

const HEADER_LEN: usize = 56;
const CHUNK: u32 = 65_536;
const LIMIT: u64 = 512 * 1024 * 1024;
const DOMAIN: &[u8] = b"nasoframe/model-chunk/v1\0";

/// Model zarfı hatası; içerik veya anahtar ayrıntısı taşımaz.
#[derive(Debug, thiserror::Error)]
pub enum ModelCryptoError {
    /// Zarf veya paket kimliği geçersizdir.
    #[error("Model zarfı biçimi geçersiz")]
    Format,
    /// Boyut veya hesaplama sınırı aşılmıştır.
    #[error("Model zarfı sınırı aşıldı")]
    Limit,
    /// Parçanın kimlik doğrulaması başarısızdır.
    #[error("Model parçası doğrulanamadı")]
    Authentication,
    /// Girdi veya çıktı işlemi başarısızdır.
    #[error("Model zarfı okuma veya yazma işlemi başarısız")]
    Io,
    /// Güvenli rastgele sayı kaynağı kullanılamadı.
    #[error("Güvenli rastgele sayı kaynağı kullanılamıyor")]
    RandomUnavailable,
}

/// Henüz kimlik doğrulaması yapılmamış zarf başlığı.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnvelopeHeader {
    /// Opak anahtar kimliği; küçük onaltılık kodlama.
    pub key_id: String,
    /// Modelin açık bayt boyutu.
    pub plain_len: u64,
    /// Açık parça kapasitesi.
    pub chunk_size: u32,
}

/// Bağımsız içerik anahtarı üretir; tampon bırakılırken sıfırlanır.
pub fn generate_content_key() -> Result<Zeroizing<[u8; 32]>, ModelCryptoError> {
    let mut key = Zeroizing::new([0; 32]);
    getrandom::fill(key.as_mut()).map_err(|_| ModelCryptoError::RandomUnavailable)?;
    Ok(key)
}

/// Rastgele 128 bit anahtar kimliğini 32 küçük onaltılık karakter olarak üretir.
pub fn generate_key_id() -> Result<String, ModelCryptoError> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| ModelCryptoError::RandomUnavailable)?;
    Ok(crate::encode_hex(&bytes))
}

/// Başlığın biçimini ayrıştırır; gövdeyi, imzayı veya AEAD etiketlerini doğrulamaz.
pub fn parse_header(envelope: &[u8]) -> Result<EnvelopeHeader, ModelCryptoError> {
    let header = envelope.get(..HEADER_LEN).ok_or(ModelCryptoError::Format)?;
    if &header[..8] != b"NASOMPK1"
        || number::<2>(header, 8)? != 1_u16.to_le_bytes()
        || number::<2>(header, 10)? != 1_u16.to_le_bytes()
        || u32::from_le_bytes(number(header, 12)?) != CHUNK
    {
        return Err(ModelCryptoError::Format);
    }
    Ok(EnvelopeHeader {
        key_id: crate::encode_hex(&header[24..40]),
        plain_len: u64::from_le_bytes(number(header, 16)?),
        chunk_size: CHUNK,
    })
}

/// Bildirilen boyuttaki girdiyi parçalı şifreler; kısa veya fazla girdiyi reddeder.
pub fn seal_model(
    mut input: impl Read,
    plain_len: u64,
    mut output: impl Write,
    id: &PackageIdentity,
    key: &Zeroizing<[u8; 32]>,
) -> Result<(), ModelCryptoError> {
    id.validate().map_err(|_| ModelCryptoError::Format)?;
    let count = chunk_count(plain_len)?;
    let mut header = [0; HEADER_LEN];
    header[..8].copy_from_slice(b"NASOMPK1");
    header[8..10].copy_from_slice(&1_u16.to_le_bytes());
    header[10..12].copy_from_slice(&1_u16.to_le_bytes());
    header[12..16].copy_from_slice(&CHUNK.to_le_bytes());
    header[16..24].copy_from_slice(&plain_len.to_le_bytes());
    header[24..40].copy_from_slice(
        &crate::decode_hex::<16>(id.key_id.as_bytes()).ok_or(ModelCryptoError::Format)?,
    );
    getrandom::fill(&mut header[40..56]).map_err(|_| ModelCryptoError::RandomUnavailable)?;
    // zeroize özelliği şifre nesnesinin anahtarını Drop sırasında temizler.
    let cipher = XChaCha20Poly1305::new((&**key).into());
    let mut buffer = Zeroizing::new(vec![0; CHUNK as usize]);
    output
        .write_all(&header)
        .map_err(|_| ModelCryptoError::Io)?;
    for counter in 0..count {
        let (length, last) = chunk_shape(plain_len, count, counter)?;
        let part = &mut buffer[..length as usize];
        input.read_exact(part).map_err(|error| {
            if error.kind() == std::io::ErrorKind::UnexpectedEof {
                ModelCryptoError::Format
            } else {
                ModelCryptoError::Io
            }
        })?;
        if last == 1 {
            let mut extra = Zeroizing::new([0; 1]);
            loop {
                match input.read(extra.as_mut()) {
                    Ok(0) => break,
                    Ok(_) => return Err(ModelCryptoError::Format),
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => return Err(ModelCryptoError::Io),
                }
            }
        }
        let aad = chunk_aad(&header, id, counter, length, last)?;
        let tag = cipher
            .encrypt_inout_detached(&nonce(&header, counter).into(), &aad, (&mut *part).into())
            .map_err(|_| ModelCryptoError::Authentication)?;
        output
            .write_all(&length.to_le_bytes())
            .and_then(|()| output.write_all(&[last]))
            .and_then(|()| output.write_all(part))
            .and_then(|()| output.write_all(&tag))
            .map_err(|_| ModelCryptoError::Io)?;
    }
    Ok(())
}

/// Zarfı paket bağlamında doğrular ve yalnız bellekte çözer.
pub fn open_model(
    envelope: &[u8],
    id: &PackageIdentity,
    key: &Zeroizing<[u8; 32]>,
) -> Result<Zeroizing<Vec<u8>>, ModelCryptoError> {
    id.validate().map_err(|_| ModelCryptoError::Format)?;
    let parsed = parse_header(envelope)?;
    let count = chunk_count(parsed.plain_len)?;
    if parsed.key_id != id.key_id {
        return Err(ModelCryptoError::Format);
    }
    let expected_len = count
        .checked_mul(21)
        .and_then(|n| n.checked_add(parsed.plain_len))
        .and_then(|n| n.checked_add(HEADER_LEN as u64))
        .ok_or(ModelCryptoError::Limit)?;
    if u64::try_from(envelope.len()).map_err(|_| ModelCryptoError::Limit)? != expected_len {
        return Err(ModelCryptoError::Format);
    }
    // Açık model için bellek ayırmadan önce tüm parça yapısı denetlenir.
    let mut remaining = &envelope[HEADER_LEN..];
    for counter in 0..count {
        let (length, last) = chunk_shape(parsed.plain_len, count, counter)?;
        take_chunk(&mut remaining, length, last)?;
    }
    if !remaining.is_empty() {
        return Err(ModelCryptoError::Format);
    }
    let capacity = usize::try_from(parsed.plain_len).map_err(|_| ModelCryptoError::Limit)?;
    let mut result = Zeroizing::new(Vec::new());
    result
        .try_reserve_exact(capacity)
        .map_err(|_| ModelCryptoError::Limit)?;
    let header = &envelope[..HEADER_LEN];
    let cipher = XChaCha20Poly1305::new((&**key).into());
    remaining = &envelope[HEADER_LEN..];
    for counter in 0..count {
        let (length, last) = chunk_shape(parsed.plain_len, count, counter)?;
        let chunk = take_chunk(&mut remaining, length, last)?;
        let start = result.len();
        result.extend_from_slice(&chunk[..length as usize]);
        let aad = chunk_aad(header, id, counter, length, last)?;
        cipher
            .decrypt_inout_detached(
                &nonce(header, counter).into(),
                &aad,
                (&mut result[start..]).into(),
                chunk[length as usize..]
                    .try_into()
                    .map_err(|_| ModelCryptoError::Format)?,
            )
            .map_err(|_| ModelCryptoError::Authentication)?;
    }
    Ok(result)
}

fn chunk_count(plain_len: u64) -> Result<u64, ModelCryptoError> {
    if plain_len == 0 {
        return Err(ModelCryptoError::Format);
    }
    if plain_len > LIMIT {
        return Err(ModelCryptoError::Limit);
    }
    plain_len
        .checked_add(u64::from(CHUNK) - 1)
        .map(|n| n / u64::from(CHUNK))
        .ok_or(ModelCryptoError::Limit)
}

fn chunk_shape(total: u64, count: u64, counter: u64) -> Result<(u32, u8), ModelCryptoError> {
    let next = counter.checked_add(1).ok_or(ModelCryptoError::Limit)?;
    let last = u8::from(next == count);
    let offset = counter
        .checked_mul(u64::from(CHUNK))
        .ok_or(ModelCryptoError::Limit)?;
    let length = total
        .checked_sub(offset)
        .ok_or(ModelCryptoError::Format)?
        .min(u64::from(CHUNK));
    Ok((
        u32::try_from(length).map_err(|_| ModelCryptoError::Limit)?,
        last,
    ))
}

fn take_chunk<'a>(
    remaining: &mut &'a [u8],
    length: u32,
    last: u8,
) -> Result<&'a [u8], ModelCryptoError> {
    if u32::from_le_bytes(number(remaining, 0)?) != length || remaining.get(4) != Some(&last) {
        return Err(ModelCryptoError::Format);
    }
    let end = usize::try_from(length)
        .map_err(|_| ModelCryptoError::Limit)?
        .checked_add(21)
        .ok_or(ModelCryptoError::Limit)?;
    let chunk = remaining.get(5..end).ok_or(ModelCryptoError::Format)?;
    *remaining = remaining.get(end..).ok_or(ModelCryptoError::Format)?;
    Ok(chunk)
}

fn number<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], ModelCryptoError> {
    let end = offset.checked_add(N).ok_or(ModelCryptoError::Limit)?;
    bytes
        .get(offset..end)
        .and_then(|v| v.try_into().ok())
        .ok_or(ModelCryptoError::Format)
}

fn nonce(header: &[u8], counter: u64) -> [u8; 24] {
    let mut nonce = [0; 24];
    nonce[..16].copy_from_slice(&header[40..56]);
    nonce[16..].copy_from_slice(&counter.to_le_bytes());
    nonce
}

// Her iki yönde aynı, tek AAD kodlaması kullanılır; özet alanı döngü yaratmaz.
fn chunk_aad(
    header: &[u8],
    id: &PackageIdentity,
    counter: u64,
    length: u32,
    last: u8,
) -> Result<Vec<u8>, ModelCryptoError> {
    let name_len = u32::try_from(id.name.len()).map_err(|_| ModelCryptoError::Limit)?;
    let version_len = u32::try_from(id.version.len()).map_err(|_| ModelCryptoError::Limit)?;
    let capacity = DOMAIN
        .len()
        .checked_add(header.len())
        .and_then(|n| n.checked_add(21))
        .and_then(|n| n.checked_add(id.name.len()))
        .and_then(|n| n.checked_add(id.version.len()))
        .ok_or(ModelCryptoError::Limit)?;
    let mut aad = Vec::new();
    aad.try_reserve_exact(capacity)
        .map_err(|_| ModelCryptoError::Limit)?;
    aad.extend_from_slice(DOMAIN);
    aad.extend_from_slice(header);
    aad.extend_from_slice(&name_len.to_le_bytes());
    aad.extend_from_slice(id.name.as_bytes());
    aad.extend_from_slice(&version_len.to_le_bytes());
    aad.extend_from_slice(id.version.as_bytes());
    aad.extend_from_slice(&counter.to_le_bytes());
    aad.extend_from_slice(&length.to_le_bytes());
    aad.push(last);
    Ok(aad)
}
