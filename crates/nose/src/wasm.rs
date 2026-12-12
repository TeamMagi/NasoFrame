//! Burun motorunun tarayıcıda kullanılan WASM arayüzü.

use wasm_bindgen::prelude::*;

use crate::{GlbMap, NoseEngine, NoseError, Rig, ToolEdit};

fn js_error(error: NoseError) -> JsError {
    JsError::new(&format!("{}: {error}", error.code()))
}

/// GLB köşe sırasını koruyan, taban geometrisine bağlı burun oturumu.
#[wasm_bindgen]
pub struct NoseSession {
    engine: NoseEngine,
    mapping: GlbMap,
    positions: Vec<f32>,
}

#[wasm_bindgen]
impl NoseSession {
    /// Rig ve GLB eşlemesini doğrulayarak yeni bir oturum oluşturur.
    #[wasm_bindgen(constructor)]
    pub fn new(
        rig_json: &str,
        glb_positions: &[f32],
        glb_to_rig: &[u32],
        rig_vertex_count: u32,
    ) -> Result<NoseSession, JsError> {
        let rig = Rig::from_json(rig_json).map_err(js_error)?;
        let mapping =
            GlbMap::new(glb_to_rig.to_vec(), rig_vertex_count as usize).map_err(js_error)?;
        let base = mapping
            .rig_positions_for(&rig, glb_positions)
            .map_err(js_error)?;
        let engine = NoseEngine::new(rig, base).map_err(js_error)?;
        Ok(Self {
            engine,
            mapping,
            positions: glb_positions.to_vec(),
        })
    }

    /// Etkilenen GLB köşe indekslerini artan sırada döndürür.
    pub fn affected(&self) -> Vec<u32> {
        self.mapping.affected_glb(&self.engine)
    }

    /// Düzenlemeleri taban geometriye uygular; etkilenen köşelerin xyz değerlerini döndürür.
    pub fn deform(&self, edits_json: &str) -> Result<Vec<f32>, JsError> {
        let edits: Vec<ToolEdit> = serde_json::from_str(edits_json).map_err(|_| {
            JsError::new("value_out_of_range: Düzenleme JSON'u geçersiz; araç adı ve sonlu değer bekleniyor.")
        })?;
        self.mapping
            .deform(&self.engine, &self.positions, &edits)
            .map_err(js_error)
    }
}
