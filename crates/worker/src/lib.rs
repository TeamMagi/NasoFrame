//! Aşama (Stage) orkestrasyonu: ingest, perceive, fit, refine, texture, package.

mod error;
mod pipeline;
mod runner;

pub use error::PipelineError;
pub use pipeline::{Pipeline, Step, StepPolicy};
pub use runner::{Worker, WorkerConfig, WorkerHandle};
