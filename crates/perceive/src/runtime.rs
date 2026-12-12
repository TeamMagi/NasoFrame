use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ort::environment::Environment;

use crate::Error;

struct RuntimeState {
    path: Option<PathBuf>,
    environment: Option<Environment>,
    broken: bool,
}

static RUNTIME: Mutex<RuntimeState> = Mutex::new(RuntimeState {
    path: None,
    environment: None,
    broken: false,
});

/// ONNX Runtime'ı yalnız açıkça belirtilen kitaplıktan süreçte bir kez kurar.
/// Aynı kitaplıkla yinelenen çağrı başarılıdır; başka kitaplığa geçiş reddedilir.
pub fn init_runtime(library_path: impl AsRef<Path>) -> Result<(), Error> {
    let path = library_path
        .as_ref()
        .canonicalize()
        .map_err(|_| Error::Runtime)?;
    if !path.is_file() {
        return Err(Error::Runtime);
    }
    let mut runtime = RUNTIME.lock().map_err(|_| Error::Runtime)?;
    if runtime.broken || runtime.path.as_ref().is_some_and(|loaded| loaded != &path) {
        return Err(Error::Runtime);
    }
    if runtime.environment.is_some() {
        return Ok(());
    }
    // ort'un null API denetimindeki assert/expect yolları dışarı panik taşımamalı.
    let builder = match std::panic::catch_unwind(|| ort::init_from(&path)) {
        Ok(result) => result.map_err(|_| Error::Runtime)?,
        Err(_) => {
            runtime.broken = true;
            return Err(Error::Runtime);
        }
    };
    // Global kitaplık yerleştirildikten sonra ortam kurulumu başarısız olsa da yol sabittir.
    runtime.path = Some(path);
    let environment = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        builder.with_name("NasoFrame").build()
    })) {
        Ok(result) => result.map_err(|_| Error::Runtime)?,
        Err(_) => {
            runtime.broken = true;
            return Err(Error::Runtime);
        }
    };
    runtime.environment = Some(environment);
    Ok(())
}

/// ORT_DYLIB_PATH zorunludur; varsayılan kitaplık adıyla arama yapılmaz.
pub fn init_runtime_from_env() -> Result<(), Error> {
    let path = std::env::var_os("ORT_DYLIB_PATH")
        .filter(|v| !v.is_empty())
        .ok_or(Error::Runtime)?;
    init_runtime(PathBuf::from(path))
}

pub(crate) fn environment() -> Result<Environment, Error> {
    RUNTIME
        .lock()
        .map_err(|_| Error::Runtime)?
        .environment
        .clone()
        .ok_or(Error::Runtime)
}
