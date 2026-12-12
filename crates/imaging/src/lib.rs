//! Görüntü işleme: decode, EXIF, kalite kontrolleri, doku atlası.

mod decode;
mod ingest;

pub use decode::{IngestLimits, decode_photo};
pub use ingest::{IngestStage, MediaSource};
