//! Taban geometri üzerinde deterministik delta birleştirme.

use std::collections::{BTreeMap, BTreeSet};

use crate::{AxisDef, NoseError, PivotDef, Rig, ToolDef, ToolEdit, Unit};

type V3 = [f64; 3];

#[derive(Debug)]
struct ResolvedTool {
    direction: V3,
    pivot: V3,
    slots: Vec<usize>,
}

/// Araç deltalarını değişmez tabandan hesaplayıp rig sırasıyla toplayan motor.
#[derive(Debug)]
pub struct NoseEngine {
    pub(crate) rig: Rig,
    base: Vec<V3>,
    affected: Vec<u32>,
    resolved: Vec<ResolvedTool>,
    middle: f64,
    d0: f64,
}

impl NoseEngine {
    /// Rig ve sonlu taban konumlarını doğrular; eksen, pivot ve orta hattı çözer.
    pub fn new(rig: Rig, base: Vec<V3>) -> Result<Self, NoseError> {
        rig.validate(base.len())?;
        if base.iter().any(|p| !finite(*p)) {
            return Err(geometry("taban köşeleri sonlu olmalı"));
        }
        let landmarks: BTreeMap<_, _> = rig
            .landmarks
            .iter()
            .map(|(name, point)| {
                let [a, b, c] = point.vertices.map(|i| base[i as usize]);
                let w = point.bary;
                (
                    name.as_str(),
                    [
                        w[0] * a[0] + w[1] * b[0] + w[2] * c[0],
                        w[0] * a[1] + w[1] * b[1] + w[2] * c[1],
                        w[0] * a[2] + w[1] * b[2] + w[2] * c[2],
                    ],
                )
            })
            .collect();
        if landmarks.values().any(|p| !finite(*p)) {
            return Err(geometry("ölçüm noktası hesabı sonlu değil"));
        }
        let landmark = |name: &str| {
            landmarks
                .get(name)
                .copied()
                .ok_or_else(|| NoseError::MissingLandmark(name.to_owned()))
        };
        let left = landmark("alar_left")?;
        let right = landmark("alar_right")?;
        let middle = 0.5 * (left[0] + right[0]);
        let d0 = (0.25 * 0.5 * (left[0] - right[0]).abs()).max(1e-4);
        if !middle.is_finite() || !d0.is_finite() {
            return Err(geometry("yanal orta hat hesabı sonlu değil"));
        }
        let affected: Vec<u32> = rig
            .tools
            .iter()
            .flat_map(|tool| tool.vertices.iter().copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let slots: BTreeMap<_, _> = affected
            .iter()
            .enumerate()
            .map(|(slot, &i)| (i, slot))
            .collect();
        let mut resolved = Vec::with_capacity(rig.tools.len());
        for tool in &rig.tools {
            let axis = match &tool.axis {
                AxisDef::Between { from, to } => sub(landmark(to)?, landmark(from)?),
                AxisDef::Fixed(axis) => *axis,
                AxisDef::Normal => cross(
                    sub(landmark("pronasale")?, landmark("nasion")?),
                    [1.0, 0.0, 0.0],
                ),
                AxisDef::LateralX => [1.0, 0.0, 0.0],
            };
            let direction = normalize(axis)
                .ok_or_else(|| geometry(&format!("{}: eksen dejenere", tool.name)))?;
            let pivot = if tool.unit == Unit::Deg {
                match &tool.pivot {
                    PivotDef::Landmark(name) => landmark(name)?,
                    PivotDef::Centroid => {
                        let total: f64 = tool.weights.iter().sum();
                        if !total.is_finite() || total <= 1e-15 {
                            return Err(geometry(&format!("{}: ağırlıklı merkez yok", tool.name)));
                        }
                        let sum = tool
                            .vertices
                            .iter()
                            .zip(&tool.weights)
                            .fold([0.0; 3], |acc, (&i, &w)| {
                                add(acc, scale(base[i as usize], w))
                            });
                        scale(sum, 1.0 / total)
                    }
                }
            } else {
                [0.0; 3]
            };
            if !finite(pivot) {
                return Err(geometry("pivot sonlu değil"));
            }
            resolved.push(ResolvedTool {
                direction,
                pivot,
                slots: tool.vertices.iter().map(|i| slots[i]).collect(),
            });
        }
        Ok(Self {
            rig,
            base,
            affected,
            resolved,
            middle,
            d0,
        })
    }

    /// Değişmez taban köşeleri, metre cinsinden.
    pub fn base(&self) -> &[[f64; 3]] {
        &self.base
    }

    /// Rig sırasındaki araç tanımları.
    pub fn tools(&self) -> &[ToolDef] {
        &self.rig.tools
    }

    /// Bütün araçların kontrol köşelerinin artan sıralı birleşimi.
    pub fn affected(&self) -> &[u32] {
        &self.affected
    }

    /// Taban köşelerden hesaplanan toplam deltalar; [`Self::affected`] sırasıyla metre.
    /// Düzenlemeler rig sırasıyla toplanır; tekrarlı araç ve geçersiz değer reddedilir.
    pub fn displacements(&self, edits: &[ToolEdit]) -> Result<Vec<V3>, NoseError> {
        let mut values = vec![None; self.rig.tools.len()];
        for edit in edits {
            let index = self
                .rig
                .tools
                .iter()
                .position(|tool| tool.name == edit.tool)
                .ok_or_else(|| NoseError::UnknownTool(edit.tool.clone()))?;
            if values[index].is_some() {
                return Err(NoseError::DuplicateTool(edit.tool.clone()));
            }
            let tool = &self.rig.tools[index];
            if !edit.value.is_finite() || edit.value < tool.min || edit.value > tool.max {
                return Err(NoseError::ValueOutOfRange {
                    tool: edit.tool.clone(),
                    value: edit.value,
                    min: tool.min,
                    max: tool.max,
                });
            }
            values[index] = Some(edit.value);
        }
        let mut deltas = vec![[0.0; 3]; self.affected.len()];
        for ((tool, resolved), value) in self.rig.tools.iter().zip(&self.resolved).zip(values) {
            let Some(value) = value.filter(|value| *value != 0.0) else {
                continue;
            };
            for ((&index, &weight), &slot) in
                tool.vertices.iter().zip(&tool.weights).zip(&resolved.slots)
            {
                if weight == 0.0 {
                    continue;
                }
                let p = self.base[index as usize];
                let delta = match (tool.unit, &tool.axis) {
                    (Unit::Mm, AxisDef::LateralX) => {
                        let side = ((p[0] - self.middle) / self.d0).clamp(-1.0, 1.0);
                        [side * weight * value * 0.5e-3, 0.0, 0.0]
                    }
                    (Unit::Mm, _) => scale(resolved.direction, weight * value * 1e-3),
                    (Unit::Deg, _) => {
                        let angle = (-weight * value).to_radians();
                        sub(
                            add(
                                resolved.pivot,
                                rotate(sub(p, resolved.pivot), resolved.direction, angle),
                            ),
                            p,
                        )
                    }
                };
                deltas[slot] = add(deltas[slot], delta);
                if !finite(deltas[slot]) {
                    return Err(geometry("yer değiştirme sonlu değil"));
                }
            }
        }
        Ok(deltas)
    }

    /// Toplam deltaları tabana ekler; sıfır delta bileşeninde tabanın bitleri korunur.
    pub fn apply(&self, edits: &[ToolEdit]) -> Result<Vec<V3>, NoseError> {
        let deltas = self.displacements(edits)?;
        let mut result = self.base.clone();
        for (&index, delta) in self.affected.iter().zip(deltas) {
            let p = &mut result[index as usize];
            for axis in 0..3 {
                if delta[axis] != 0.0 {
                    p[axis] += delta[axis];
                }
            }
            if !finite(*p) {
                return Err(geometry("sonuç köşesi sonlu değil"));
            }
        }
        Ok(result)
    }
}

fn geometry(reason: &str) -> NoseError {
    NoseError::InvalidGeometry(reason.to_owned())
}

pub(crate) fn finite(p: V3) -> bool {
    p.iter().all(|x| x.is_finite())
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, k: f64) -> V3 {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(crate) fn normalize(a: V3) -> Option<V3> {
    let n = dot(a, a).sqrt();
    (finite(a) && n.is_finite() && n > 1e-12).then(|| scale(a, 1.0 / n))
}

fn rotate(v: V3, axis: V3, angle: f64) -> V3 {
    let (sin, cos) = angle.sin_cos();
    add(
        add(scale(v, cos), scale(cross(axis, v), sin)),
        scale(axis, dot(axis, v) * (1.0 - cos)),
    )
}
