//! Araç uygulama: kontrol köşelerini değere göre kaydırır veya döndürür.

use std::collections::BTreeMap;

use super::geometry::{V3, add, cross, dot, normalize, scale, sub};
use super::{AxisDef, PivotDef, Rig, RigError, ToolDef, Unit};

impl Rig {
    /// Aracı `value` (mm veya derece) ile uygular; köşe sırası korunur.
    ///
    /// Yalnız aracın kontrol köşeleri değişir. `value` sınır dışı veya sonlu
    /// değilse [`RigError::ValueOutOfRange`], araç yoksa [`RigError::UnknownTool`].
    ///
    /// `value == 0` köşeleri bayt düzeyinde aynı döndürür.
    ///
    /// Anlam (v1):
    /// - **Öteleme** (mm; `axis` ≠ `LateralX`): köşe `weight · value · eksen` kadar kayar
    ///   (eksen birim vektör, mm → m dönüşümüyle).
    /// - **Yanal** (mm; `axis` = `LateralX`): `value` toplam genişlik değişimidir;
    ///   köşe, orta hatta göre tarafına göre `±weight · value / 2` kadar X'te kayar.
    ///   Orta hat `alar_left`/`alar_right` ortasıdır; orta hatta çok yakın köşeler
    ///   yumuşakça azalan işaretle (`clamp(dx / d0, -1, 1)`) kayar.
    /// - **Dönüş** (derece): köşe, pivot etrafında `eksen` boyunca `-weight · value`
    ///   derece döner (sağ el kuralı). `tip_rotation` için `+X` ekseninde bu,
    ///   pozitif değerde ucun yukarı (kranial) dönmesidir.
    pub fn apply_tool(
        &self,
        vertices: &[[f64; 3]],
        tool: &str,
        value: f64,
    ) -> Result<Vec<[f64; 3]>, RigError> {
        let def = self
            .tools
            .iter()
            .find(|t| t.name == tool)
            .ok_or_else(|| RigError::UnknownTool(tool.to_owned()))?;
        if !value.is_finite() || value < def.min || value > def.max {
            return Err(RigError::ValueOutOfRange {
                tool: def.name.clone(),
                value,
                min: def.min,
                max: def.max,
            });
        }
        if def.vertices.len() != def.weights.len() {
            return Err(RigError::Invalid {
                reason: format!("{}: köşe ve ağırlık sayıları farklı", def.name),
            });
        }
        if let Some(&bad) = def.vertices.iter().find(|&&v| v as usize >= vertices.len()) {
            return Err(RigError::Degenerate {
                reason: format!(
                    "{}: kontrol köşesi {bad} aralık dışında (köşe sayısı {})",
                    def.name,
                    vertices.len()
                ),
            });
        }

        if value == 0.0 {
            return Ok(vertices.to_vec());
        }
        let landmarks = self.landmark_positions(vertices);
        let mut out = vertices.to_vec();

        match (def.unit, &def.axis) {
            (Unit::Mm, AxisDef::LateralX) => {
                let left = landmark(&landmarks, "alar_left")?;
                let right = landmark(&landmarks, "alar_right")?;
                let middle = 0.5 * (left[0] + right[0]);
                let d0 = (0.25 * 0.5 * (left[0] - right[0]).abs()).max(1e-4);
                for (&index, &weight) in def.vertices.iter().zip(&def.weights) {
                    let p = vertices[index as usize];
                    let side = ((p[0] - middle) / d0).clamp(-1.0, 1.0);
                    out[index as usize][0] = p[0] + side * weight * value * 0.5e-3;
                }
            }
            (Unit::Mm, axis) => {
                let direction = resolve_axis(axis, &landmarks, &def.name)?;
                for (&index, &weight) in def.vertices.iter().zip(&def.weights) {
                    let p = vertices[index as usize];
                    out[index as usize] = add(p, scale(direction, weight * value * 1e-3));
                }
            }
            (Unit::Deg, axis) => {
                let direction = resolve_axis(axis, &landmarks, &def.name)?;
                let pivot = resolve_pivot(def, vertices, &landmarks)?;
                for (&index, &weight) in def.vertices.iter().zip(&def.weights) {
                    let p = vertices[index as usize];
                    let angle = (-weight * value).to_radians();
                    out[index as usize] = add(pivot, rotate(sub(p, pivot), direction, angle));
                }
            }
        }
        Ok(out)
    }
}

fn landmark(map: &BTreeMap<String, V3>, name: &str) -> Result<V3, RigError> {
    map.get(name)
        .copied()
        .ok_or_else(|| RigError::MissingLandmark(name.to_owned()))
}

/// Ekseni birim vektöre çözer.
fn resolve_axis(
    axis: &AxisDef,
    landmarks: &BTreeMap<String, V3>,
    tool: &str,
) -> Result<V3, RigError> {
    let degenerate = |what: &str| RigError::Degenerate {
        reason: format!("{tool}: {what} ekseni sıfır uzunluklu"),
    };
    match axis {
        AxisDef::Between { from, to } => {
            let direction = sub(landmark(landmarks, to)?, landmark(landmarks, from)?);
            normalize(direction).ok_or_else(|| degenerate(&format!("{from}→{to}")))
        }
        AxisDef::Fixed(v) => normalize(*v).ok_or_else(|| degenerate("sabit")),
        AxisDef::LateralX => Ok([1.0, 0.0, 0.0]),
        AxisDef::Normal => {
            // Sırt profili normali: (nasion→pronasale) × (+X); sagittal düzlemde,
            // dışa (öne/yukarı) bakar.
            let line = sub(
                landmark(landmarks, "pronasale")?,
                landmark(landmarks, "nasion")?,
            );
            normalize(cross(line, [1.0, 0.0, 0.0])).ok_or_else(|| degenerate("profil normali"))
        }
    }
}

/// Pivot konumu (giriş köşelerinden).
fn resolve_pivot(
    def: &ToolDef,
    vertices: &[[f64; 3]],
    landmarks: &BTreeMap<String, V3>,
) -> Result<V3, RigError> {
    match &def.pivot {
        PivotDef::Landmark(name) => landmark(landmarks, name),
        PivotDef::Centroid => {
            let total: f64 = def.weights.iter().sum();
            if total <= 1e-15 {
                return Err(RigError::Degenerate {
                    reason: format!("{}: ağırlıkların toplamı sıfır, merkez yok", def.name),
                });
            }
            let sum = def
                .vertices
                .iter()
                .zip(&def.weights)
                .fold([0.0; 3], |acc, (&i, &w)| {
                    add(acc, scale(vertices[i as usize], w))
                });
            Ok(scale(sum, 1.0 / total))
        }
    }
}

/// Rodrigues dönüşü: `v` vektörünü birim `axis` etrafında `angle` radyan döndürür.
fn rotate(v: V3, axis: V3, angle: f64) -> V3 {
    let (sin, cos) = angle.sin_cos();
    add(
        add(scale(v, cos), scale(cross(axis, v), sin)),
        scale(axis, dot(axis, v) * (1.0 - cos)),
    )
}
