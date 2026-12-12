use naso_contracts::{TensorSpec, TensorType};

use crate::Error;

/// Satır öncelikli, bitişik tensör verisi.
#[derive(Debug, Clone, PartialEq)]
pub enum TensorData {
    /// 32 bit kayan noktalı elemanlar.
    F32(Vec<f32>),
    /// 8 bit işaretsiz elemanlar.
    U8(Vec<u8>),
    /// 64 bit işaretli elemanlar.
    I64(Vec<i64>),
}

/// ONNX Runtime tiplerinden bağımsız giriş veya çıkış tensörü.
#[derive(Debug, Clone, PartialEq)]
pub struct Tensor {
    /// Eksen sırasına göre eleman sayıları; boş şekil skaler belirtir.
    pub shape: Vec<usize>,
    /// Şeklin eleman sayısıyla eşleşen bitişik veri.
    pub data: TensorData,
}

impl Tensor {
    pub(crate) fn validate(&self, spec: &TensorSpec) -> Result<(), Error> {
        let (dtype, len, size) = match &self.data {
            TensorData::F32(v) => (TensorType::F32, v.len(), 4),
            TensorData::U8(v) => (TensorType::U8, v.len(), 1),
            TensorData::I64(v) => (TensorType::I64, v.len(), 8),
        };
        if dtype != spec.dtype
            || self.shape.len() != spec.shape.len()
            || self
                .shape
                .iter()
                .zip(&spec.shape)
                .any(|(&actual, expected)| {
                    i64::try_from(actual).is_err() || expected.is_some_and(|v| actual != v as usize)
                })
        {
            return Err(Error::Input);
        }
        let count = element_count(&self.shape).ok_or(Error::Input)?;
        if count != len
            || count
                .checked_mul(size)
                .is_none_or(|bytes| bytes > isize::MAX as usize)
        {
            return Err(Error::Input);
        }
        Ok(())
    }

    pub(crate) fn zeros(shape: Vec<usize>, dtype: TensorType) -> Result<Self, Error> {
        if shape.iter().any(|&v| i64::try_from(v).is_err()) {
            return Err(Error::Input);
        }
        let count = element_count(&shape).ok_or(Error::Input)?;
        fn zeros<T: Default + Clone>(count: usize) -> Result<Vec<T>, Error> {
            if count
                .checked_mul(size_of::<T>())
                .is_none_or(|bytes| bytes > isize::MAX as usize)
            {
                return Err(Error::Input);
            }
            let mut result = Vec::new();
            result
                .try_reserve_exact(count)
                .map_err(|_| Error::Internal)?;
            result.resize(count, T::default());
            Ok(result)
        }
        let data = match dtype {
            TensorType::F32 => TensorData::F32(zeros(count)?),
            TensorType::U8 => TensorData::U8(zeros(count)?),
            TensorType::I64 => TensorData::I64(zeros(count)?),
            TensorType::F16 => return Err(Error::UnsupportedType),
        };
        Ok(Self { shape, data })
    }
}

fn element_count(shape: &[usize]) -> Option<usize> {
    shape
        .iter()
        .try_fold(1usize, |count, &dim| count.checked_mul(dim))
}
