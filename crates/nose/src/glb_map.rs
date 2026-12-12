//! Dikiş için çoğaltılmış GLB köşelerini rig deltalarına bağlar.

use crate::{NoseEngine, NoseError, Rig, ToolEdit};

/// Bir eşlemede izin verilen en yüksek rig köşe sayısı.
pub const MAX_RIG_VERTICES: usize = 10_000_000;

/// GLB köşesinden rig köşesine, köşe sırasını koruyan eşleme.
#[derive(Debug, Clone)]
pub struct GlbMap {
    glb_to_rig: Vec<u32>,
    first: Vec<Option<usize>>,
}

impl GlbMap {
    /// Rig köşe sayısının 1 ile [`MAX_RIG_VERTICES`] arasında, eşleme indekslerinin rig
    /// aralığında ve GLB sayısının u32 ile gösterilebilir olduğunu doğrular.
    pub fn new(glb_to_rig: Vec<u32>, rig_vertex_count: usize) -> Result<Self, NoseError> {
        if !(1..=MAX_RIG_VERTICES).contains(&rig_vertex_count) {
            return Err(mapping("rig köşe sayısı izin verilen aralığın dışında"));
        }
        if glb_to_rig.len() > u32::MAX as usize {
            return Err(mapping("GLB köşe sayısı u32 aralığını aşıyor"));
        }
        if glb_to_rig.iter().any(|&i| i as usize >= rig_vertex_count) {
            return Err(mapping("rig köşe indeksi aralık dışında"));
        }
        let mut first = vec![None; rig_vertex_count];
        for (index, &rig_index) in glb_to_rig.iter().enumerate() {
            first[rig_index as usize].get_or_insert(index);
        }
        Ok(Self { glb_to_rig, first })
    }

    /// Kullanılan bütün araç ve landmark köşelerinin GLB karşılığı olduğunu doğrular.
    /// Motor kurulumundan önce çağrılmalıdır; [`Self::rig_positions_for`] bunu birlikte yapar.
    pub fn validate_rig(&self, rig: &Rig) -> Result<(), NoseError> {
        rig.validate(self.first.len())?;
        for index in rig
            .tools
            .iter()
            .flat_map(|tool| tool.vertices.iter())
            .chain(
                rig.landmarks
                    .values()
                    .flat_map(|point| point.vertices.iter()),
            )
        {
            if self.first[*index as usize].is_none() {
                return Err(mapping(&format!(
                    "kullanılan rig köşesi {index} için GLB köşesi yok"
                )));
            }
        }
        Ok(())
    }

    /// Kapsam denetiminden sonra rig tabanını üretir; motor kurulumu için önerilen yol.
    pub fn rig_positions_for(
        &self,
        rig: &Rig,
        glb_positions: &[f32],
    ) -> Result<Vec<[f64; 3]>, NoseError> {
        self.validate_rig(rig)?;
        self.rig_positions(glb_positions)
    }

    /// Her rig köşesi için ilk GLB karşılığını alır; kopyaların uzaklığı en fazla 1e-6 metredir.
    ///
    /// Karşılığı olmayan köşeler sonlu `[0, 0, 0]` ile doldurulur. Bu konumlar kullanılmadan
    /// önce [`Self::validate_rig`] çağrılmalıdır; eksik köşe yalnız rig onu kullanmıyorsa geçerlidir.
    pub fn rig_positions(&self, glb_positions: &[f32]) -> Result<Vec<[f64; 3]>, NoseError> {
        self.validate_positions(glb_positions)?;
        let mut positions = vec![[0.0; 3]; self.first.len()];
        for (rig_index, first) in self.first.iter().enumerate() {
            if let Some(index) = first {
                positions[rig_index] = position(glb_positions, *index);
            }
        }
        Ok(positions)
    }

    /// Motorun kontrol köşelerine eşlenen GLB köşeleri, artan sırayla.
    pub fn affected_glb(&self, engine: &NoseEngine) -> Vec<u32> {
        self.glb_to_rig
            .iter()
            .enumerate()
            .filter_map(|(index, rig_index)| {
                engine
                    .affected()
                    .binary_search(rig_index)
                    .ok()
                    .map(|_| index as u32)
            })
            .collect()
    }

    /// Yalnız etkilenen GLB köşelerinin yeni xyz bileşenlerini döndürür.
    ///
    /// Her bileşen `(f64::from(taban) + delta) as f32` ile hesaplanır;
    /// delta tam sıfırsa özgün f32 bitleri korunur. Çıktı [`Self::affected_glb`] sırasındadır.
    pub fn deform(
        &self,
        engine: &NoseEngine,
        glb_positions: &[f32],
        edits: &[ToolEdit],
    ) -> Result<Vec<f32>, NoseError> {
        if engine.base().len() != self.first.len() {
            return Err(mapping("motor ve eşleme köşe sayıları farklı"));
        }
        self.validate_rig(&engine.rig)?;
        self.validate_positions(glb_positions)?;
        let deltas = engine.displacements(edits)?;
        let mut result = Vec::new();
        for (index, rig_index) in self.glb_to_rig.iter().enumerate() {
            let Ok(slot) = engine.affected().binary_search(rig_index) else {
                continue;
            };
            for axis in 0..3 {
                let base = glb_positions[3 * index + axis];
                let delta = deltas[slot][axis];
                let value = if delta == 0.0 {
                    base
                } else {
                    (f64::from(base) + delta) as f32
                };
                if !value.is_finite() {
                    return Err(NoseError::InvalidGeometry(
                        "GLB sonucu sonlu değil".to_owned(),
                    ));
                }
                result.push(value);
            }
        }
        Ok(result)
    }

    fn validate_positions(&self, positions: &[f32]) -> Result<(), NoseError> {
        if positions.len() / 3 != self.glb_to_rig.len() || !positions.len().is_multiple_of(3) {
            return Err(mapping("GLB xyz uzunluğu eşlemeyle uyuşmuyor"));
        }
        if positions.iter().any(|value| !value.is_finite()) {
            return Err(mapping("GLB konumları sonlu olmalı"));
        }
        for (index, &rig_index) in self.glb_to_rig.iter().enumerate() {
            if let Some(first) = self.first[rig_index as usize] {
                let a = position(positions, index);
                let b = position(positions, first);
                let distance_squared: f64 = a.iter().zip(b).map(|(a, b)| (a - b).powi(2)).sum();
                if distance_squared > 1e-12 {
                    return Err(mapping(&format!(
                        "rig köşesi {rig_index} kopyaları 1e-6 metreden fazla ayrışıyor"
                    )));
                }
            }
        }
        Ok(())
    }
}

fn position(positions: &[f32], index: usize) -> [f64; 3] {
    [
        f64::from(positions[3 * index]),
        f64::from(positions[3 * index + 1]),
        f64::from(positions[3 * index + 2]),
    ]
}

fn mapping(reason: &str) -> NoseError {
    NoseError::InvalidMapping(reason.to_owned())
}
