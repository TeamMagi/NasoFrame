use crate::{ContractError, JobId};
use std::collections::HashSet;
/// Düzenleme belgesi sözleşmesinin sürümü.
pub const EDIT_SCHEMA_VERSION: u32 = 1;
/// Tek bir rig aracına uygulanan düzenleme.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct ToolEdit {
    /// Rig aracının adı.
    pub tool: String,
    /// Rig aracının biriminde değer; mm veya derece.
    pub value: f64,
}

/// Tekrar uygulanabilir düzenleme belgesi.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct EditDocument {
    /// Sözleşme sürümü.
    pub schema_version: u32,
    /// İş kimliği.
    pub job_id: JobId,
    /// Şablon özeti.
    pub template_hash: String,
    /// Rig özeti.
    pub rig_hash: String,
    /// Araç düzenlemeleri.
    pub edits: Vec<ToolEdit>,
}
impl EditDocument {
    /// Sürümü ve sözleşmenin değişmezlerini doğrular.
    pub fn validate(&self) -> Result<(), ContractError> {
        crate::error::validate_version(self.schema_version, EDIT_SCHEMA_VERSION)?;
        let mut tools = HashSet::new();
        for edit in &self.edits {
            if !edit.value.is_finite() {
                return Err(ContractError::InvalidValue("edits.value".into()));
            }
            if !tools.insert(&edit.tool) {
                return Err(ContractError::InvalidValue("edits.tool: tekrar".into()));
            }
        }
        Ok(())
    }
}
