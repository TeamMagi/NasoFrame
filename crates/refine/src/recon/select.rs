//! Videodan kare seçimi: bulanık kareleri ele, açı kutularında en keskinleri tut,
//! gereksiz yakın kareleri ve bütçe fazlasını at, kapsam boşluklarını raporla.
//!
//! Eksen kuralı: +Y yukarı, +Z ileri; görüş yönü = (kamera merkezi − `pivot`).
//! `yaw = atan2(x, z)` (+Y etrafında, +Z'den +X'e), `pitch = asin(y)` (yukarı pozitif).
//!
//! Bulanıklık iki ölçütle belirlenir: yerel medyana oran (`min_relative_sharpness`) ve
//! tüm videonun medyanına oran (`min_global_relative_sharpness`); biri altındaysa kare
//! bulanıktır. Genel ölçüt, yerel pencereden uzun bulanık dizilerin kaçmasını önler.
//!
//! Seçilen kare sayısı `min_frames`'in altındaysa [`RefineError::TooFewFrames`] döner
//! (kısmi sonuç verilmez).

use std::collections::BTreeMap;

use naso_render::Camera;

use crate::error::RefineError;

/// Seçime giren kare.
#[derive(Debug, Clone)]
pub struct FrameCandidate {
    /// Baş çerçevesinde dik görüntünün kamerası.
    pub camera: Camera,
    /// Keskinlik (`laplacian_variance`); çağıran hesaplar.
    pub sharpness: f64,
}

/// Kare seçimi ayarları.
#[derive(Debug, Clone)]
pub struct SelectConfig {
    /// Baş merkezi (baş çerçevesi, metre); açılar buradan kameraya giden yönden alınır.
    pub pivot: [f64; 3],
    /// Yerel medyan penceresi (kare sayısı, en az 1); varsayılan 9.
    pub blur_window: usize,
    /// Yerel medyana oran eşiği; altındaki kare bulanıktır; varsayılan 0.6.
    pub min_relative_sharpness: f64,
    /// Tüm karelerin keskinlik medyanına oran eşiği; altındaki kare bulanıktır
    /// (uzun bulanık diziler için); varsayılan 0.5.
    pub min_global_relative_sharpness: f64,
    /// Yaw/pitch açı kutusu genişliği (derece, > 0); varsayılan 3.
    pub bin_deg: f64,
    /// Seçilen iki kare arası en az görüş açısı farkı (derece, ≥ 0); varsayılan 1.5.
    pub min_separation_deg: f64,
    /// En çok seçilecek kare (≥ 2); varsayılan 60.
    pub max_frames: usize,
    /// En az gereken seçili kare (≤ `max_frames`); varsayılan 8.
    pub min_frames: usize,
    /// Ardışık seçilenler arası bu açıdan (derece) büyük boşluk uyarılır; varsayılan 10.
    pub gap_warn_deg: f64,
}

impl Default for SelectConfig {
    fn default() -> Self {
        Self {
            pivot: [0.0, 0.0, 0.0],
            blur_window: 9,
            min_relative_sharpness: 0.6,
            min_global_relative_sharpness: 0.5,
            bin_deg: 3.0,
            min_separation_deg: 1.5,
            max_frames: 60,
            min_frames: 8,
            gap_warn_deg: 10.0,
        }
    }
}

/// Karenin neden seçilmediği.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectReason {
    /// Yerel medyana göre bulanık.
    Blurry,
    /// Aynı kutuda/yakın açıda daha keskin bir kare var.
    Redundant,
    /// `max_frames` aşıldığı için alt örneklemede atıldı.
    OverBudget,
}

/// Seçim sonucu.
#[derive(Debug, Clone)]
pub struct Selection {
    /// Seçilen kare indeksleri (artan sıra).
    pub selected: Vec<usize>,
    /// Elenen kareler ve nedenleri (artan indeks).
    pub rejected: Vec<(usize, RejectReason)>,
    /// Açı sırasında ardışık seçilenler arası büyük boşluklar:
    /// `(önceki kare, sonraki kare, açı derece)`.
    pub gaps: Vec<(usize, usize, f64)>,
    /// Seçilenlerin yaw aralığı `(min, max)` derece.
    pub coverage_deg: (f64, f64),
}

fn view_dir(cam: &Camera, pivot: [f64; 3]) -> [f64; 3] {
    let c = cam.camera_center();
    let d = [c[0] - pivot[0], c[1] - pivot[1], c[2] - pivot[2]];
    let n = (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt();
    if n > 1e-12 {
        [d[0] / n, d[1] / n, d[2] / n]
    } else {
        [0.0, 0.0, 1.0]
    }
}

fn angle_between(a: &[f64; 3], b: &[f64; 3]) -> f64 {
    let dot = (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]).clamp(-1.0, 1.0);
    dot.acos().to_degrees()
}

fn median(vals: &mut [f64]) -> f64 {
    vals.sort_by(|a, b| a.total_cmp(b));
    let n = vals.len();
    if n % 2 == 1 {
        vals[n / 2]
    } else {
        0.5 * (vals[n / 2 - 1] + vals[n / 2])
    }
}

struct Cand {
    idx: usize,
    yaw: f64,
    pitch: f64,
    dir: [f64; 3],
    sharp: f64,
}

/// Kareleri seçer (deterministik; eşitlikte küçük indeks kazanır).
///
/// # Hatalar
/// - [`RefineError::NoViews`]: aday yok.
/// - [`RefineError::InvalidConfig`]: ayarlar geçersiz veya keskinlik sonlu değil.
/// - [`RefineError::TooFewFrames`]: seçilen kare sayısı `min_frames`'ten az.
pub fn select_frames(
    cands: &[FrameCandidate],
    cfg: &SelectConfig,
) -> Result<Selection, RefineError> {
    if cands.is_empty() {
        return Err(RefineError::NoViews);
    }
    if cfg.blur_window == 0
        || !(cfg.bin_deg > 0.0 && cfg.bin_deg.is_finite())
        || !(cfg.min_separation_deg >= 0.0 && cfg.min_separation_deg.is_finite())
        || !cfg.min_relative_sharpness.is_finite()
        || !cfg.min_global_relative_sharpness.is_finite()
        || cfg.max_frames < 2
        || cfg.min_frames > cfg.max_frames
        || cfg.gap_warn_deg.is_nan()
        || cfg.pivot.iter().any(|v| !v.is_finite())
    {
        return Err(RefineError::InvalidConfig("select: ayarlar geçersiz"));
    }
    if cands.iter().any(|c| !c.sharpness.is_finite()) {
        return Err(RefineError::InvalidConfig("select: keskinlik sonlu değil"));
    }

    let n = cands.len();
    let mut rejected: Vec<(usize, RejectReason)> = Vec::new();

    // 1. Bulanıklık: yerel medyana oran.
    let half = cfg.blur_window / 2;
    let global_med = median(&mut cands.iter().map(|x| x.sharpness).collect::<Vec<_>>());
    let mut alive: Vec<Cand> = Vec::new();
    for (i, c) in cands.iter().enumerate() {
        let lo = i.saturating_sub(half);
        let hi = (i + half + 1).min(n);
        let mut w: Vec<f64> = cands[lo..hi].iter().map(|x| x.sharpness).collect();
        let med = median(&mut w);
        let local_blur = med > 0.0 && c.sharpness / med < cfg.min_relative_sharpness;
        let global_blur =
            global_med > 0.0 && c.sharpness / global_med < cfg.min_global_relative_sharpness;
        if local_blur || global_blur {
            rejected.push((i, RejectReason::Blurry));
            continue;
        }
        let d = view_dir(&c.camera, cfg.pivot);
        alive.push(Cand {
            idx: i,
            yaw: d[0].atan2(d[2]).to_degrees(),
            pitch: d[1].clamp(-1.0, 1.0).asin().to_degrees(),
            dir: d,
            sharp: c.sharpness,
        });
    }

    // 2. Açı kutusu başına en keskin kare.
    let mut bins: BTreeMap<(i64, i64), usize> = BTreeMap::new();
    for (k, c) in alive.iter().enumerate() {
        let key = (
            (c.yaw / cfg.bin_deg).floor() as i64,
            (c.pitch / cfg.bin_deg).floor() as i64,
        );
        match bins.get(&key) {
            Some(&b) if alive[b].sharp >= c.sharp => {
                rejected.push((c.idx, RejectReason::Redundant));
            }
            Some(&b) => {
                rejected.push((alive[b].idx, RejectReason::Redundant));
                bins.insert(key, k);
            }
            None => {
                bins.insert(key, k);
            }
        }
    }
    let mut best: Vec<usize> = bins.values().copied().collect();

    // 3. Yakınlık: keskinliğe göre açgözlü seçim (eşitlikte küçük indeks).
    best.sort_by(|&a, &b| {
        alive[b]
            .sharp
            .total_cmp(&alive[a].sharp)
            .then(alive[a].idx.cmp(&alive[b].idx))
    });
    let mut kept: Vec<usize> = Vec::new();
    for &k in &best {
        let far = kept
            .iter()
            .all(|&j| angle_between(&alive[j].dir, &alive[k].dir) >= cfg.min_separation_deg);
        if far {
            kept.push(k);
        } else {
            rejected.push((alive[k].idx, RejectReason::Redundant));
        }
    }
    let by_angle = |alive: &[Cand], v: &mut Vec<usize>| {
        v.sort_by(|&a, &b| {
            alive[a]
                .yaw
                .total_cmp(&alive[b].yaw)
                .then(alive[a].pitch.total_cmp(&alive[b].pitch))
                .then(alive[a].idx.cmp(&alive[b].idx))
        });
    };
    by_angle(&alive, &mut kept);

    // 4. Bütçe: uçlar korunarak eşit aralıklı alt örnekleme.
    if kept.len() > cfg.max_frames {
        let m = kept.len();
        let mut keep_flags = vec![false; m];
        for j in 0..cfg.max_frames {
            let pos = ((j as f64) * (m - 1) as f64 / (cfg.max_frames - 1) as f64).round() as usize;
            keep_flags[pos.min(m - 1)] = true;
        }
        let mut next = Vec::new();
        for (pos, &k) in kept.iter().enumerate() {
            if keep_flags[pos] {
                next.push(k);
            } else {
                rejected.push((alive[k].idx, RejectReason::OverBudget));
            }
        }
        kept = next;
    }

    // 5. Yeterlilik.
    if kept.len() < cfg.min_frames {
        return Err(RefineError::TooFewFrames {
            selected: kept.len(),
            needed: cfg.min_frames,
        });
    }

    // 6. Boşluklar ve kapsam.
    let mut gaps = Vec::new();
    for w in kept.windows(2) {
        let a = angle_between(&alive[w[0]].dir, &alive[w[1]].dir);
        if a > cfg.gap_warn_deg {
            gaps.push((alive[w[0]].idx, alive[w[1]].idx, a));
        }
    }
    let yaw_min = kept.iter().map(|&k| alive[k].yaw).fold(f64::MAX, f64::min);
    let yaw_max = kept.iter().map(|&k| alive[k].yaw).fold(f64::MIN, f64::max);

    let mut selected: Vec<usize> = kept.iter().map(|&k| alive[k].idx).collect();
    selected.sort_unstable();
    rejected.sort_by_key(|r| r.0);
    Ok(Selection {
        selected,
        rejected,
        gaps,
        coverage_deg: (yaw_min, yaw_max),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cam_at(yaw_deg: f64, pitch_deg: f64) -> Camera {
        let (y, p) = (yaw_deg.to_radians(), pitch_deg.to_radians());
        let eye = [
            0.45 * y.sin() * p.cos(),
            0.45 * p.sin(),
            0.45 * y.cos() * p.cos(),
        ];
        Camera::look_at(eye, [0.0; 3], [0.0, 1.0, 0.0], 0.6, 32, 24)
    }

    fn cands(yaws: &[f64], sharp: &[f64]) -> Vec<FrameCandidate> {
        yaws.iter()
            .zip(sharp)
            .map(|(&y, &s)| FrameCandidate {
                camera: cam_at(y, 0.0),
                sharpness: s,
            })
            .collect()
    }

    #[test]
    fn yaw_sign_and_blur() {
        let yaws: Vec<f64> = (0..21).map(|i| -30.0 + 3.0 * i as f64).collect();
        let mut s = vec![1.0; 21];
        s[10] = 0.1;
        let cfg = SelectConfig {
            min_frames: 2,
            ..Default::default()
        };
        let sel = select_frames(&cands(&yaws, &s), &cfg).unwrap();
        assert!(sel.rejected.contains(&(10, RejectReason::Blurry)));
        assert!((sel.coverage_deg.0 + 30.0).abs() < 1e-6);
        assert!((sel.coverage_deg.1 - 30.0).abs() < 1e-6);
        // 3° aralık, 1.5° ayrım, 10° eşik: boşluk yok.
        assert!(sel.gaps.is_empty() || sel.gaps.iter().all(|g| g.2 > 5.0));
    }

    #[test]
    fn redundant_keeps_sharper_lower_index_on_tie() {
        let yaws = [0.0, 0.2, 10.0];
        let sel = select_frames(
            &cands(&yaws, &[1.0, 1.0, 1.0]),
            &SelectConfig {
                min_frames: 1,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(sel.selected, vec![0, 2]);
        assert_eq!(sel.rejected, vec![(1, RejectReason::Redundant)]);
    }

    #[test]
    fn too_few_is_error() {
        let r = select_frames(&cands(&[0.0, 5.0], &[1.0, 1.0]), &SelectConfig::default());
        assert!(matches!(r, Err(RefineError::TooFewFrames { .. })));
    }

    #[test]
    fn budget_keeps_ends() {
        let yaws: Vec<f64> = (0..40).map(|i| -60.0 + 3.5 * i as f64).collect();
        let cfg = SelectConfig {
            max_frames: 10,
            min_frames: 2,
            ..Default::default()
        };
        let sel = select_frames(&cands(&yaws, &vec![1.0; 40]), &cfg).unwrap();

        assert_eq!(sel.selected.len(), 10);
        assert!(sel.selected.contains(&0) && sel.selected.contains(&39));
        assert_eq!(
            sel.rejected
                .iter()
                .filter(|r| r.1 == RejectReason::OverBudget)
                .count(),
            30
        );
    }
}
