//! Kişiye özel ölçüm noktası konumları ve klinik ölçümler.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::geometry::{V3, angle_deg, bary_point, cross, dist, norm, sub};
use super::{Rig, SurfacePoint};

/// Burun ölçümleri; uzunluklar mm, açılar derece.
///
/// Bir ölçüm noktası yoksa veya geometri dejenere ise ilgili değer `NaN` olur.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(test, derive(ts_rs::TS), ts(export))]
pub struct Measurements {
    /// Burun uzunluğu: `nasion`–`pronasale` uzaklığı (mm).
    pub nose_length_mm: f64,
    /// Uç projeksiyonu: `pronasale.z - subnasale.z` (mm, +Z ileri).
    pub tip_projection_mm: f64,
    /// Alar genişlik: `alar_left`–`alar_right` uzaklığı (mm).
    pub alar_width_mm: f64,
    /// Nazofrontal açı: `nasion` köşeli `glabella`–`nasion`–`pronasale` (derece).
    pub nasofrontal_angle_deg: f64,
    /// Nazolabiyal açı: `subnasale` köşeli `columella`–`subnasale`–`labrale_superius` (derece).
    pub nasolabial_angle_deg: f64,
    /// Dorsal profil sapması: `rhinion`un `nasion`–`pronasale` doğrusuna uzaklığı (mm, ≥ 0).
    pub dorsal_deviation_mm: f64,
}

/// Noktanın yüzünün köşe konumları; indeks `vertices` dışındaysa `None`.
fn corners(point: &SurfacePoint, vertices: &[[f64; 3]]) -> Option<[V3; 3]> {
    let [a, b, c] = point.vertices;
    Some([
        *vertices.get(a as usize)?,
        *vertices.get(b as usize)?,
        *vertices.get(c as usize)?,
    ])
}

impl Rig {
    /// Ölçüm noktalarının köşelerdeki konumları (metre).
    ///
    /// Yüzü veya köşesi `vertices` dışında kalan noktalar sonuca girmez.
    pub fn landmark_positions(&self, vertices: &[[f64; 3]]) -> BTreeMap<String, [f64; 3]> {
        self.landmarks
            .iter()
            .filter_map(|(name, point)| {
                let corners = corners(point, vertices)?;
                Some((
                    name.clone(),
                    bary_point(corners[0], corners[1], corners[2], point.bary),
                ))
            })
            .collect()
    }

    /// Klinik ölçümler (mm ve derece).
    pub fn measurements(&self, vertices: &[[f64; 3]]) -> Measurements {
        let p = self.landmark_positions(vertices);
        let get = |name: &str| p.get(name).copied();
        let mm = |v: Option<f64>| v.map_or(f64::NAN, |x| x * 1000.0);
        let deg = |v: Option<f64>| v.unwrap_or(f64::NAN);

        let nose_length = get("nasion").zip(get("pronasale")).map(|(a, b)| dist(a, b));
        let tip_projection = get("pronasale")
            .zip(get("subnasale"))
            .map(|(t, s)| t[2] - s[2]);
        let alar_width = get("alar_left")
            .zip(get("alar_right"))
            .map(|(l, r)| dist(l, r));
        let nasofrontal = get("glabella")
            .zip(get("nasion"))
            .zip(get("pronasale"))
            .map(|((g, n), t)| angle_deg(sub(g, n), sub(t, n)));
        let nasolabial = get("columella")
            .zip(get("subnasale"))
            .zip(get("labrale_superius"))
            .map(|((c, s), l)| angle_deg(sub(c, s), sub(l, s)));
        let deviation =
            get("rhinion")
                .zip(get("nasion"))
                .zip(get("pronasale"))
                .map(|((r, n), t)| {
                    let line = sub(t, n);
                    let length = norm(line);
                    if length < 1e-15 {
                        f64::NAN
                    } else {
                        norm(cross(sub(r, n), line)) / length
                    }
                });

        Measurements {
            nose_length_mm: mm(nose_length),
            tip_projection_mm: mm(tip_projection),
            alar_width_mm: mm(alar_width),
            nasofrontal_angle_deg: deg(nasofrontal),
            nasolabial_angle_deg: deg(nasolabial),
            dorsal_deviation_mm: mm(deviation),
        }
    }
}
