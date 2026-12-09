//! `.nfm` (NasoFrame face model) ikili kap biçimi.
//!
//! Düzen little-endian'dır:
//!
//! ```text
//! [0..8)            magic b"NASOFM01"
//! [8..12)           u32 json_len
//! [12..12+json_len) UTF-8 JSON başlık
//! ...               sıfır dolgu; veri bölümü 8 bayta hizalı başlar
//! sonra             dizilerin ham baytları
//! ```
//!
//! Başlıktaki `offset` değerleri veri bölümünün başından sayılır.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::FaceModelError;

/// Dosyanın ilk 8 baytı.
pub(crate) const MAGIC: &[u8; 8] = b"NASOFM01";

/// Bu crate'in yazdığı/okuduğu format sürümü.
pub(crate) const FORMAT_VERSION: u32 = 1;

/// Veri bölümünün hizalama baytı.
const ALIGN: usize = 8;

/// Dizi öğe türü.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Dtype {
    /// 32 bit IEEE 754 kayan nokta.
    F32,
    /// 64 bit IEEE 754 kayan nokta.
    F64,
    /// 32 bit işaretsiz tam sayı.
    U32,
    /// 32 bit işaretli tam sayı.
    I32,
}

impl Dtype {
    /// Başlıktaki metinden türü çözer.
    pub(crate) fn parse(text: &str) -> Option<Self> {
        match text {
            "f32" => Some(Self::F32),
            "f64" => Some(Self::F64),
            "u32" => Some(Self::U32),
            "i32" => Some(Self::I32),
            _ => None,
        }
    }

    /// Başlığa yazılan metin.
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::U32 => "u32",
            Self::I32 => "i32",
        }
    }

    /// Tek öğenin bayt boyu.
    pub(crate) fn item_size(self) -> usize {
        match self {
            Self::F32 | Self::U32 | Self::I32 => 4,
            Self::F64 => 8,
        }
    }

    /// Kayan nokta türü mü?
    pub(crate) fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64)
    }
}

/// Başlıktaki tek bir dizi tanımı.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct ArrayDesc {
    /// `f32`, `f64`, `u32` veya `i32`.
    pub(crate) dtype: String,
    /// C-order (satır ana) boyutlar.
    pub(crate) shape: Vec<usize>,
    /// Veri bölümü başından bayt cinsinden başlangıç.
    pub(crate) offset: u64,
    /// Dizinin bayt cinsinden uzunluğu.
    pub(crate) nbytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Header {
    format_version: u32,
    source: String,
    license: String,
    arrays: BTreeMap<String, ArrayDesc>,
}

/// Ayrıştırılmış `.nfm` dosyası: başlık alanları ve ham veri bölümü.
#[derive(Debug, Clone)]
pub(crate) struct NfmFile {
    /// Modelin kaynağı (ör. `"FLAME 2023 Open"`).
    pub(crate) source: String,
    /// Modelin lisansı.
    pub(crate) license: String,
    /// Dizi tanımları.
    pub(crate) arrays: BTreeMap<String, ArrayDesc>,
    /// Ham veri bölümü.
    pub(crate) data: Vec<u8>,
}

/// Bir diziye ödünç görünüm.
pub(crate) struct ArrayView<'a> {
    /// Dizinin öğe türü.
    pub(crate) dtype: Dtype,
    /// C-order boyutlar.
    pub(crate) shape: Vec<usize>,
    /// Ham öğe baytları.
    pub(crate) bytes: &'a [u8],
}

/// `value`'yu `ALIGN` katına yukarı yuvarlar.
fn align_up(value: usize) -> Option<usize> {
    value
        .checked_add(ALIGN - 1)
        .map(|padded| padded & !(ALIGN - 1))
}

/// Dizinin şeklinden beklenen bayt sayısını hesaplar.
fn expected_nbytes(name: &str, shape: &[usize], item_size: usize) -> Result<usize, FaceModelError> {
    let mut count: usize = 1;
    for &dim in shape {
        count = count
            .checked_mul(dim)
            .ok_or_else(|| FaceModelError::InvalidShape {
                name: name.to_owned(),
                expected: "taşmayan boyutlar".to_owned(),
                got: shape.to_vec(),
            })?;
    }
    count
        .checked_mul(item_size)
        .ok_or_else(|| FaceModelError::InvalidShape {
            name: name.to_owned(),
            expected: "taşmayan bayt sayısı".to_owned(),
            got: shape.to_vec(),
        })
}

/// Tüm dizi tanımlarını veri bölümüne karşı doğrular.
fn validate_descriptors(
    arrays: &BTreeMap<String, ArrayDesc>,
    data_len: usize,
) -> Result<(), FaceModelError> {
    for (name, desc) in arrays {
        let dtype = Dtype::parse(&desc.dtype).ok_or_else(|| FaceModelError::UnsupportedDtype {
            name: name.clone(),
            dtype: desc.dtype.clone(),
        })?;
        let expected = expected_nbytes(name, &desc.shape, dtype.item_size())?;
        if desc.nbytes != expected as u64 {
            return Err(FaceModelError::ByteLength {
                name: name.clone(),
                expected,
                got: usize::try_from(desc.nbytes).unwrap_or(usize::MAX),
            });
        }
        let start = usize::try_from(desc.offset).map_err(|_| FaceModelError::ArrayOutOfBounds {
            name: name.clone(),
            offset: desc.offset,
            nbytes: desc.nbytes,
            data_len,
        })?;
        let end = start
            .checked_add(expected)
            .ok_or_else(|| FaceModelError::ArrayOutOfBounds {
                name: name.clone(),
                offset: desc.offset,
                nbytes: desc.nbytes,
                data_len,
            })?;
        if end > data_len {
            return Err(FaceModelError::ArrayOutOfBounds {
                name: name.clone(),
                offset: desc.offset,
                nbytes: desc.nbytes,
                data_len,
            });
        }
    }
    Ok(())
}

/// Bayt dilimini `.nfm` olarak ayrıştırır.
///
/// Herhangi bir eksiklik veya tutarsızlıkta [`FaceModelError`] döner; asla panik üretmez.
pub(crate) fn parse(bytes: &[u8]) -> Result<NfmFile, FaceModelError> {
    if bytes.len() < 12 {
        return Err(FaceModelError::TooShort {
            needed: 12,
            got: bytes.len(),
        });
    }

    let mut magic = [0_u8; 8];
    magic.copy_from_slice(&bytes[..8]);
    if &magic != MAGIC {
        return Err(FaceModelError::BadMagic {
            expected: *MAGIC,
            got: magic,
        });
    }

    let json_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let header_end = 12_usize
        .checked_add(json_len)
        .ok_or(FaceModelError::TooShort {
            needed: usize::MAX,
            got: bytes.len(),
        })?;
    let json = bytes.get(12..header_end).ok_or(FaceModelError::TooShort {
        needed: header_end,
        got: bytes.len(),
    })?;

    let header: Header = serde_json::from_slice(json)?;
    if header.format_version != FORMAT_VERSION {
        return Err(FaceModelError::UnsupportedFormatVersion(u64::from(
            header.format_version,
        )));
    }

    let data_start = align_up(header_end).ok_or(FaceModelError::TooShort {
        needed: usize::MAX,
        got: bytes.len(),
    })?;
    let data = bytes
        .get(data_start..)
        .ok_or(FaceModelError::TooShort {
            needed: data_start,
            got: bytes.len(),
        })?
        .to_vec();

    validate_descriptors(&header.arrays, data.len())?;

    Ok(NfmFile {
        source: header.source,
        license: header.license,
        arrays: header.arrays,
        data,
    })
}

impl NfmFile {
    /// Adlandırılmış diziye görünüm döndürür.
    pub(crate) fn view(&self, name: &str) -> Result<ArrayView<'_>, FaceModelError> {
        let desc = self
            .arrays
            .get(name)
            .ok_or_else(|| FaceModelError::MissingArray {
                name: name.to_owned(),
            })?;
        let dtype = Dtype::parse(&desc.dtype).ok_or_else(|| FaceModelError::UnsupportedDtype {
            name: name.to_owned(),
            dtype: desc.dtype.clone(),
        })?;
        let start = usize::try_from(desc.offset).map_err(|_| FaceModelError::ArrayOutOfBounds {
            name: name.to_owned(),
            offset: desc.offset,
            nbytes: desc.nbytes,
            data_len: self.data.len(),
        })?;
        let nbytes =
            usize::try_from(desc.nbytes).map_err(|_| FaceModelError::ArrayOutOfBounds {
                name: name.to_owned(),
                offset: desc.offset,
                nbytes: desc.nbytes,
                data_len: self.data.len(),
            })?;
        let end = start
            .checked_add(nbytes)
            .ok_or_else(|| FaceModelError::ArrayOutOfBounds {
                name: name.to_owned(),
                offset: desc.offset,
                nbytes: desc.nbytes,
                data_len: self.data.len(),
            })?;
        let bytes = self
            .data
            .get(start..end)
            .ok_or_else(|| FaceModelError::ArrayOutOfBounds {
                name: name.to_owned(),
                offset: desc.offset,
                nbytes: desc.nbytes,
                data_len: self.data.len(),
            })?;
        Ok(ArrayView {
            dtype,
            shape: desc.shape.clone(),
            bytes,
        })
    }
}

impl ArrayView<'_> {
    /// Diziyi `f64` vektörüne çevirir (f32 değerler f64'e genişletilir).
    pub(crate) fn floats(&self, name: &str) -> Result<Vec<f64>, FaceModelError> {
        if !self.dtype.is_float() {
            return Err(FaceModelError::DtypeMismatch {
                name: name.to_owned(),
                expected: "f32 veya f64",
                got: self.dtype.as_str().to_owned(),
            });
        }
        let values: Vec<f64> = match self.dtype {
            Dtype::F32 => self
                .bytes
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| f32::from_le_bytes(*c) as f64)
                .collect(),
            Dtype::F64 => self
                .bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| f64::from_le_bytes(*c))
                .collect(),
            Dtype::U32 | Dtype::I32 => unreachable!("dtype yukarıda kontrol edildi"),
        };
        if let Some(index) = values.iter().position(|v| !v.is_finite()) {
            return Err(FaceModelError::NonFinite {
                name: name.to_owned(),
                index,
            });
        }
        Ok(values)
    }

    /// Diziyi `u32` vektörüne çevirir.
    pub(crate) fn u32s(&self, name: &str) -> Result<Vec<u32>, FaceModelError> {
        if self.dtype != Dtype::U32 {
            return Err(FaceModelError::DtypeMismatch {
                name: name.to_owned(),
                expected: "u32",
                got: self.dtype.as_str().to_owned(),
            });
        }
        Ok(self
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| u32::from_le_bytes(*c))
            .collect())
    }

    /// Diziyi `i32` vektörüne çevirir.
    pub(crate) fn i32s(&self, name: &str) -> Result<Vec<i32>, FaceModelError> {
        if self.dtype != Dtype::I32 {
            return Err(FaceModelError::DtypeMismatch {
                name: name.to_owned(),
                expected: "i32",
                got: self.dtype.as_str().to_owned(),
            });
        }
        Ok(self
            .bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|c| i32::from_le_bytes(*c))
            .collect())
    }
}

/// Yazılacak bir dizi: ad, tür, şekil ve ham little-endian baytlar.
pub(crate) struct WriteArray {
    /// Dizinin adı.
    pub(crate) name: &'static str,
    /// Öğe türü.
    pub(crate) dtype: Dtype,
    /// C-order boyutlar.
    pub(crate) shape: Vec<usize>,
    /// Ham little-endian öğe baytları.
    pub(crate) bytes: Vec<u8>,
}

/// Dizileri `.nfm` baytlarına paketler.
///
/// Çıktı deterministiktir: aynı girdi her zaman aynı baytları üretir.
pub(crate) fn write(source: &str, license: &str, arrays: Vec<WriteArray>) -> Vec<u8> {
    let mut data = Vec::new();
    let mut descriptors = BTreeMap::new();

    for array in arrays {
        while data.len() % ALIGN != 0 {
            data.push(0);
        }
        let offset = data.len() as u64;
        let nbytes = array.bytes.len() as u64;
        descriptors.insert(
            array.name.to_owned(),
            ArrayDesc {
                dtype: array.dtype.as_str().to_owned(),
                shape: array.shape,
                offset,
                nbytes,
            },
        );
        data.extend_from_slice(&array.bytes);
    }

    let header = Header {
        format_version: FORMAT_VERSION,
        source: source.to_owned(),
        license: license.to_owned(),
        arrays: descriptors,
    };
    let json = serde_json::to_vec(&header).expect("sabit şemalı başlık her zaman serileşir");

    let mut out = Vec::with_capacity(12 + json.len() + ALIGN + data.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(json.len() as u32).to_le_bytes());
    out.extend_from_slice(&json);
    while out.len() % ALIGN != 0 {
        out.push(0);
    }
    out.extend_from_slice(&data);
    out
}
