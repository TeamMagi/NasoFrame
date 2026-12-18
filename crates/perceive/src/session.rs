use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use naso_contracts::{ModelManifest, TensorLayout, TensorSpec, TensorType};
use ort::session::{Session, SessionInputValue};
use ort::value::{DynValue, Outlet, TensorElementType, ValueType};

use crate::{Error, ModelPackage, Tensor, TensorData, runtime};

/// Modeli çalıştıracak sağlayıcı seçimi.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    /// Platformdaki etkin GPU sağlayıcılarını sırayla, ardından CPU'yu dener.
    Auto,
    /// CPU üzerinde çalıştırır.
    Cpu,
    /// CUDA üzerinde çalıştırır; cargo özelliği gerektirir.
    Cuda,
    /// DirectML üzerinde çalıştırır; cargo özelliği gerektirir.
    DirectMl,
    /// macOS CoreML üzerinde çalıştırır.
    CoreMl,
}

struct State {
    session: Session,
    warmed: bool,
}

/// Giriş/çıkış sözleşmesi doğrulanmış, eşzamanlı kullanılabilen model oturumu.
pub struct ModelSession {
    state: Mutex<State>,
    manifest: ModelManifest,
    provider: Provider,
}

impl ModelSession {
    /// Doğrulanmış paketin aynı model baytlarından oturum oluşturur.
    pub fn new(package: &ModelPackage, provider: Provider) -> Result<Self, Error> {
        let candidates = candidates(provider, package.protected)?;
        let environment = runtime::environment()?;
        validate_specs(&package.manifest.inputs)?;
        validate_specs(&package.manifest.outputs)?;
        for candidate in candidates {
            match build_session(&environment, &package.bytes, candidate) {
                Ok(session) => {
                    compare_outlets(session.inputs(), &package.manifest.inputs)?;
                    compare_outlets(session.outputs(), &package.manifest.outputs)?;
                    return Ok(Self {
                        state: Mutex::new(State {
                            session,
                            warmed: false,
                        }),
                        manifest: package.manifest.clone(),
                        provider: candidate,
                    });
                }
                Err(_) if provider == Provider::Auto && candidate != Provider::Cpu => continue,
                Err(error) => return Err(error),
            }
        }
        Err(Error::Gpu)
    }

    /// Başarıyla kurulan sağlayıcıyı döndürür. Sağlayıcının desteklemediği düğümleri
    /// ONNX Runtime CPU'da çalıştırır.
    pub fn provider(&self) -> Provider {
        self.provider
    }

    /// Sıfır girdilerle bir kez ısınır; başarılı ısınma yinelenmez.
    pub fn warm_up(&self) -> Result<(), Error> {
        let mut state = self.state.lock().map_err(|_| Error::Internal)?;
        if state.warmed {
            return Ok(());
        }
        let mut inputs = BTreeMap::new();
        for spec in &self.manifest.inputs {
            let shape = spec
                .shape
                .iter()
                .enumerate()
                .map(|(axis, size)| {
                    size.map(|v| v as usize).unwrap_or_else(|| {
                        if spec.shape.len() == 4 {
                            let (h, w) = match self.manifest.preprocess.layout {
                                TensorLayout::Nchw => (2, 3),
                                TensorLayout::Nhwc => (1, 2),
                            };
                            if axis == h {
                                return self.manifest.preprocess.height as usize;
                            }
                            if axis == w {
                                return self.manifest.preprocess.width as usize;
                            }
                        }
                        1
                    })
                })
                .collect();
            inputs.insert(spec.name.clone(), Tensor::zeros(shape, spec.dtype)?);
        }
        self.run_locked(&mut state.session, inputs)?;
        state.warmed = true;
        Ok(())
    }

    /// Giriş adlarını, türlerini ve boyutlarını doğrulayıp modeli çalıştırır.
    pub fn run(&self, inputs: BTreeMap<String, Tensor>) -> Result<BTreeMap<String, Tensor>, Error> {
        self.validate_inputs(&inputs)?;
        let mut state = self.state.lock().map_err(|_| Error::Internal)?;
        self.run_locked(&mut state.session, inputs)
    }

    fn validate_inputs(&self, inputs: &BTreeMap<String, Tensor>) -> Result<(), Error> {
        if inputs.len() != self.manifest.inputs.len() {
            return Err(Error::Input);
        }
        for spec in &self.manifest.inputs {
            inputs.get(&spec.name).ok_or(Error::Input)?.validate(spec)?;
        }
        Ok(())
    }

    fn run_locked(
        &self,
        session: &mut Session,
        inputs: BTreeMap<String, Tensor>,
    ) -> Result<BTreeMap<String, Tensor>, Error> {
        self.validate_inputs(&inputs)?;
        let error = if self.provider == Provider::Cpu {
            Error::Internal
        } else {
            Error::Gpu
        };
        let values = inputs
            .into_iter()
            .map(|(name, tensor)| {
                let shape = tensor.shape;
                let value: SessionInputValue<'static> = match tensor.data {
                    TensorData::F32(v) => {
                        ort::value::Tensor::from_array((shape, v.into_boxed_slice()))
                            .map_err(|_| error)?
                            .into()
                    }
                    TensorData::U8(v) => {
                        ort::value::Tensor::from_array((shape, v.into_boxed_slice()))
                            .map_err(|_| error)?
                            .into()
                    }
                    TensorData::I64(v) => {
                        ort::value::Tensor::from_array((shape, v.into_boxed_slice()))
                            .map_err(|_| error)?
                            .into()
                    }
                };
                Ok((name, value))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let outputs = session.run(values).map_err(|_| error)?;
        let mut result = BTreeMap::new();
        for spec in &self.manifest.outputs {
            let value = outputs.get(&spec.name).ok_or(error)?;
            let tensor = extract(value, spec.dtype).map_err(|_| error)?;
            tensor.validate(spec).map_err(|_| error)?;
            result.insert(spec.name.clone(), tensor);
        }
        Ok(result)
    }
}

fn extract(value: &DynValue, dtype: TensorType) -> Result<Tensor, Error> {
    fn copied<T: ort::value::PrimitiveTensorElementType + Clone>(
        value: &DynValue,
    ) -> Result<(Vec<usize>, Vec<T>), Error> {
        let (shape, data) = value
            .try_extract_tensor::<T>()
            .map_err(|_| Error::Internal)?;
        let shape = shape
            .iter()
            .map(|&v| usize::try_from(v).map_err(|_| Error::Internal))
            .collect::<Result<_, _>>()?;
        Ok((shape, data.to_vec()))
    }
    let (shape, data) = match dtype {
        TensorType::F32 => {
            let (s, v) = copied::<f32>(value)?;
            (s, TensorData::F32(v))
        }
        TensorType::U8 => {
            let (s, v) = copied::<u8>(value)?;
            (s, TensorData::U8(v))
        }
        TensorType::I64 => {
            let (s, v) = copied::<i64>(value)?;
            (s, TensorData::I64(v))
        }
        TensorType::F16 => return Err(Error::UnsupportedType),
    };
    Ok(Tensor { shape, data })
}

pub(crate) fn candidates(provider: Provider, protected: bool) -> Result<Vec<Provider>, Error> {
    if protected && provider == Provider::CoreMl {
        return Err(Error::Gpu);
    }
    if provider != Provider::Auto {
        return Ok(vec![provider]);
    }
    let mut providers = vec![
        #[cfg(target_os = "macos")]
        Provider::CoreMl,
        #[cfg(all(not(target_os = "macos"), feature = "cuda"))]
        Provider::Cuda,
        #[cfg(all(not(target_os = "macos"), feature = "directml"))]
        Provider::DirectMl,
        Provider::Cpu,
    ];
    // CoreML dönüştürülmüş modeli geçici dizine yazdığı için korumalı modda kapalıdır.
    if protected {
        providers.retain(|candidate| *candidate != Provider::CoreMl);
    }
    Ok(providers)
}

fn build_session(
    environment: &ort::environment::Environment,
    bytes: &[u8],
    provider: Provider,
) -> Result<Session, Error> {
    let error = if provider == Provider::Cpu {
        Error::Incompatible
    } else {
        Error::Gpu
    };
    let mut builder = Session::builder(environment).map_err(|_| error)?;
    let ep = match provider {
        Provider::Cpu => ort::ep::CPU::default().build(),
        #[cfg(feature = "cuda")]
        Provider::Cuda => ort::ep::CUDA::default().build(),
        #[cfg(feature = "directml")]
        Provider::DirectMl => {
            builder = builder
                .with_memory_pattern(false)
                .map_err(|_| error)?
                .with_parallel_execution(false)
                .map_err(|_| error)?;
            ort::ep::DirectML::default().build()
        }
        #[cfg(target_os = "macos")]
        Provider::CoreMl => ort::ep::CoreML::default().build(),
        _ => return Err(Error::Gpu),
    };
    // Sağlayıcı kurulamazsa oturum hata verir. Tek tek düğümlerin CPU'ya atanması
    // kapatılmaz: ORT şekil işlemlerini bilerek CPU'da koşturur ve çoğu gerçek modelde
    // GPU sağlayıcısının desteklemediği düğümler bulunur.
    builder = builder
        .with_execution_providers([ep.error_on_failure()])
        .map_err(|_| error)?;
    // Korumalı baytlar diske çıkmamalı: optimize model yolu, ORT disk önbelleği
    // ve TensorRT motor önbelleği açılmaz; oturum yalnız bellekten kurulur.
    builder.commit_from_memory(bytes).map_err(|_| error)
}

fn validate_specs(specs: &[TensorSpec]) -> Result<(), Error> {
    if specs.is_empty() {
        return Err(Error::Incompatible);
    }
    let mut names = BTreeSet::new();
    for spec in specs {
        if spec.name.is_empty() || spec.name.contains('\0') || !names.insert(&spec.name) {
            return Err(Error::Incompatible);
        }
        if spec.dtype == TensorType::F16 {
            return Err(Error::UnsupportedType);
        }
    }
    Ok(())
}

fn compare_outlets(outlets: &[Outlet], specs: &[TensorSpec]) -> Result<(), Error> {
    if outlets.len() != specs.len() {
        return Err(Error::Incompatible);
    }
    for spec in specs {
        let outlet = outlets
            .iter()
            .find(|outlet| outlet.name() == spec.name)
            .ok_or(Error::Incompatible)?;
        let ValueType::Tensor { ty, shape, .. } = outlet.dtype() else {
            return Err(Error::Incompatible);
        };
        let expected = match spec.dtype {
            TensorType::F32 => TensorElementType::Float32,
            TensorType::U8 => TensorElementType::Uint8,
            TensorType::I64 => TensorElementType::Int64,
            TensorType::F16 => return Err(Error::UnsupportedType),
        };
        if *ty != expected
            || shape.len() != spec.shape.len()
            || shape
                .iter()
                .zip(&spec.shape)
                .any(|(&actual, expected)| match expected {
                    Some(size) => actual != i64::from(*size),
                    None => actual != -1,
                })
        {
            return Err(Error::Incompatible);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_does_not_create_plaintext_cache() {
        let protected = candidates(Provider::Auto, true).unwrap();
        assert!(!protected.contains(&Provider::CoreMl));
        assert_eq!(protected.last(), Some(&Provider::Cpu));
        let mut expected = candidates(Provider::Auto, false).unwrap();
        expected.retain(|provider| *provider != Provider::CoreMl);
        assert_eq!(protected, expected);
        assert_eq!(candidates(Provider::CoreMl, true), Err(Error::Gpu));
        assert_eq!(candidates(Provider::Cpu, true), Ok(vec![Provider::Cpu]));
    }
}
