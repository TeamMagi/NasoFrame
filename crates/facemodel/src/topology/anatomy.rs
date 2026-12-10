//! Orta sagital profil analiziyle anatomik noktaların bulunması.
//!
//! Yöntem modelden bağımsızdır ve deterministiktir: en büyük bağlı bileşen
//! (kafa) alınır, göz küreleri ayrı küçük bileşenler olarak tanınır; orta
//! düzleme yakın ön yüz köşelerinden `z(y)` silüeti çıkarılır ve bu eğri
//! üzerinde burun, dudak ve çene noktaları ardışık pencerelerle aranır. Her
//! pencere bir önceki noktanın altında/üstünde başladığı için sıralama
//! (`nasion.y > pronasale.y > subnasale.y > …`) yapıdan garantidir.
//!
//! Eksen kuralı: +Y yukarı, +Z ileri, +X kişinin solu, metre.

use std::collections::BTreeMap;

use naso_mesh::TriMesh;

use crate::topology::error::TopologyError;

type V3 = [f64; 3];

/// Profil eğrisinin eşit aralıklı örnek sayısı.
const PROFILE_SAMPLES: usize = 320;
/// Ham profil kutu sayısı.
const PROFILE_BINS: f64 = 240.0;
/// Orta düzleme yakınlık eşiği (kafa genişliğine oranı).
const MIDLINE_FRACTION: f64 = 0.015;
/// Burun referans uzunluğu (m); `Anatomy::scale` bunun karşılığıdır.
pub const REFERENCE_SCALE: f64 = 0.10;

/// Anatomik noktalar ve göz/ölçek bilgisi.
///
/// Konumlar metredir. Profil noktalarının `x` değeri 0'dır (orta düzlem);
/// yüzeye oturtma rig kurucusunun işidir.
#[derive(Debug, Clone, PartialEq)]
pub struct Anatomy {
    /// Kaş arası en çıkık nokta.
    pub glabella: V3,
    /// Burun kökü (profildeki en içbükey dönüş).
    pub nasion: V3,
    /// Sırtın orta-alt noktası.
    pub rhinion: V3,
    /// Burun ucunun hemen üstündeki sırt noktası.
    pub supratip: V3,
    /// Burun ucu (profilde en büyük `z`).
    pub pronasale: V3,
    /// Burun ucu ile subnasale arasındaki kolumella noktası.
    pub columella: V3,
    /// Burun tabanı–üst dudak birleşimi.
    pub subnasale: V3,
    /// Üst dudak kızıllığının üst sınırı.
    pub labrale_superius: V3,
    /// Dudak aralığı.
    pub stomion: V3,
    /// Alt dudak kızıllığının alt sınırı.
    pub labrale_inferius: V3,
    /// Çene ucu (alt dudak altındaki en çıkık nokta).
    pub pogonion: V3,
    /// Çenenin alt noktası.
    pub menton: V3,
    /// Sol alar nokta (+X).
    pub alar_left: V3,
    /// Sağ alar nokta (−X).
    pub alar_right: V3,
    /// Sol alar kıvrım (alar–yanak birleşimi).
    pub alar_crease_left: V3,
    /// Sağ alar kıvrım.
    pub alar_crease_right: V3,
    /// Sol göz merkezi (göz küresi bileşeninden ya da tahmin).
    pub eye_center_left: V3,
    /// Sağ göz merkezi.
    pub eye_center_right: V3,
    /// Göz merkezleri ayrı göz küresi bileşenlerinden mi alındı?
    pub eyes_detected: bool,
    /// Sol göz küresi bileşeninin köşeleri (yoksa boş).
    pub left_eye_ball: Vec<u32>,
    /// Sağ göz küresi bileşeninin köşeleri (yoksa boş).
    pub right_eye_ball: Vec<u32>,
    /// Burun ucu köşesi.
    pub nose_tip_vertex: u32,
    /// Çene ucu (pogonion) köşesi.
    pub pogonion_vertex: u32,
    /// Sol göz referans köşesi.
    pub left_eye_vertex: u32,
    /// Sağ göz referans köşesi.
    pub right_eye_vertex: u32,
    /// Anatomik ölçek: `nasion`–`pogonion` uzaklığı (m).
    pub scale: f64,
    /// Kafa bileşeninin `x` genişliği (m).
    pub head_width: f64,
    /// Kafa bileşeninin en yüksek `y` değeri.
    pub head_top_y: f64,
}

impl Anatomy {
    /// Ad ve konumuyla profil/burun noktaları (rapor için sabit sırada).
    pub fn named_points(&self) -> Vec<(&'static str, V3)> {
        vec![
            ("glabella", self.glabella),
            ("nasion", self.nasion),
            ("rhinion", self.rhinion),
            ("supratip", self.supratip),
            ("pronasale", self.pronasale),
            ("columella", self.columella),
            ("subnasale", self.subnasale),
            ("labrale_superius", self.labrale_superius),
            ("stomion", self.stomion),
            ("labrale_inferius", self.labrale_inferius),
            ("pogonion", self.pogonion),
            ("menton", self.menton),
            ("alar_left", self.alar_left),
            ("alar_right", self.alar_right),
            ("alar_crease_left", self.alar_crease_left),
            ("alar_crease_right", self.alar_crease_right),
            ("eye_center_left", self.eye_center_left),
            ("eye_center_right", self.eye_center_right),
        ]
    }
}

fn err(reason: impl Into<String>) -> TopologyError {
    TopologyError::Axis {
        reason: format!("anatomi analizi: {}", reason.into()),
    }
}

/// Yüzlerle bağlı bileşenler; her biri artan köşe listesi, bileşenler en küçük
/// köşe indeksine göre sıralı. Hiçbir yüzde geçmeyen köşeler yok sayılır.
fn components(mesh: &TriMesh) -> Vec<Vec<u32>> {
    let n = mesh.positions.len();
    let mut parent: Vec<u32> = (0..n as u32).collect();
    fn find(parent: &mut [u32], mut x: u32) -> u32 {
        while parent[x as usize] != x {
            parent[x as usize] = parent[parent[x as usize] as usize];
            x = parent[x as usize];
        }
        x
    }
    let mut used = vec![false; n];
    for &[a, b, c] in &mesh.faces {
        for v in [a, b, c] {
            used[v as usize] = true;
        }
        for (p, q) in [(a, b), (b, c)] {
            let (rp, rq) = (find(&mut parent, p), find(&mut parent, q));
            if rp != rq {
                parent[rp.max(rq) as usize] = rp.min(rq);
            }
        }
    }
    let mut groups: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for v in 0..n as u32 {
        if used[v as usize] {
            let root = find(&mut parent, v);
            groups.entry(root).or_default().push(v);
        }
    }
    groups.into_values().collect()
}

/// Profil örneği: eşit `y` aralıklı, `z` doğrusal ara değerli.
struct Profile {
    /// `y` değerleri, azalan (0 = en üst).
    y: Vec<f64>,
    /// Ham `z`.
    z: Vec<f64>,
    /// Yumuşatılmış `z`.
    zs: Vec<f64>,
    /// Örneğe en yakın gerçek köşe.
    vertex: Vec<u32>,
    /// Örnek aralığı (m).
    dy: f64,
}

impl Profile {
    fn len(&self) -> usize {
        self.y.len()
    }

    fn point(&self, i: usize) -> V3 {
        [0.0, self.y[i], self.z[i]]
    }

    /// Alta doğru `gap` (m) uzaklığın örnek sayısı karşılığı.
    fn steps(&self, gap: f64) -> usize {
        (gap / self.dy).round().max(0.0) as usize
    }

    /// `from` örneğinin altındaki pencere `[lo_gap, hi_gap]` (m); en az 1 örnek aşağıda.
    fn window_down(
        &self,
        from: usize,
        lo_gap: f64,
        hi_gap: f64,
    ) -> Result<(usize, usize), TopologyError> {
        let last = self.len() - 1;
        if from >= last {
            return Err(err("profil çok kısa: alt noktalar için yer kalmadı"));
        }
        let lo = (from + self.steps(lo_gap).max(1)).min(last);
        let hi = (from + self.steps(hi_gap).max(1)).min(last).max(lo);
        Ok((lo, hi))
    }

    /// `from` örneğinin üstündeki pencere; en az 1 örnek yukarıda, `min_index` altına inmez.
    fn window_up(
        &self,
        from: usize,
        lo_gap: f64,
        hi_gap: f64,
        min_index: usize,
    ) -> Result<(usize, usize), TopologyError> {
        if from <= min_index {
            return Err(err("profil çok kısa: üst noktalar için yer kalmadı"));
        }
        let near = from
            .saturating_sub(self.steps(lo_gap).max(1))
            .max(min_index);
        let far = from
            .saturating_sub(self.steps(hi_gap).max(1))
            .max(min_index)
            .min(near);
        Ok((far, near))
    }

    /// `i` noktasında aşağı yönde dönüş açısı (radyan): `atan2(çapraz, nokta)`.
    /// Pozitif: eğri içbükey (z düşüşü yavaşlıyor), negatif: dışbükey/keskin düşüş.
    fn turning(&self, i: usize, span: usize) -> f64 {
        let last = self.len() - 1;
        let (a, b) = (i.saturating_sub(span), (i + span).min(last));
        let ax = (i - a) as f64 * self.dy;
        let ay = self.zs[i] - self.zs[a];
        let bx = (b - i) as f64 * self.dy;
        let by = self.zs[b] - self.zs[i];
        (ax * by - ay * bx).atan2(ax * bx + ay * by)
    }

    /// Penceredeki `zs` en büyük örnek (eşitlikte üstteki).
    fn argmax_z(&self, (lo, hi): (usize, usize)) -> usize {
        (lo..=hi).fold(lo, |best, i| {
            if self.zs[i] > self.zs[best] + 1e-12 {
                i
            } else {
                best
            }
        })
    }

    /// Penceredeki `zs` en küçük örnek (eşitlikte üstteki).
    fn argmin_z(&self, (lo, hi): (usize, usize)) -> usize {
        (lo..=hi).fold(lo, |best, i| {
            if self.zs[i] < self.zs[best] - 1e-12 {
                i
            } else {
                best
            }
        })
    }

    /// Penceredeki dönüş açısı en büyük (`max`) ya da en küçük örnek.
    fn argturn(&self, (lo, hi): (usize, usize), span: usize, max: bool) -> usize {
        let sign = if max { 1.0 } else { -1.0 };
        (lo..=hi).fold(lo, |best, i| {
            if sign * self.turning(i, span) > sign * self.turning(best, span) + 1e-12 {
                i
            } else {
                best
            }
        })
    }
}

/// Orta düzlem silüetinden eşit aralıklı profil çıkarır.
fn build_profile(mesh: &TriMesh, head: &[u32], width: f64) -> Result<Profile, TopologyError> {
    let positions = &mesh.positions;
    let (zmin, zmax) = head
        .iter()
        .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), &v| {
            let z = positions[v as usize][2];
            (lo.min(z), hi.max(z))
        });
    let z_mid = 0.5 * (zmin + zmax);

    let mut threshold = MIDLINE_FRACTION * width;
    let mut candidates: Vec<u32> = Vec::new();
    for _ in 0..4 {
        candidates = head
            .iter()
            .copied()
            .filter(|&v| {
                let p = positions[v as usize];
                p[0].abs() <= threshold && p[2] > z_mid
            })
            .collect();
        if candidates.len() >= 12 {
            break;
        }
        threshold *= 2.0;
    }
    if candidates.len() < 12 {
        return Err(err("orta düzlem yakınında yeterli ön yüz köşesi yok"));
    }

    let (y_hi, y_lo) =
        candidates
            .iter()
            .fold((f64::NEG_INFINITY, f64::INFINITY), |(hi, lo), &v| {
                let y = positions[v as usize][1];
                (hi.max(y), lo.min(y))
            });
    let range = y_hi - y_lo;
    if !range.is_finite() || range <= 0.0 {
        return Err(err("profil yüksekliği geçersiz"));
    }
    let bin = range / PROFILE_BINS;

    // Kutu başına en dışa (en büyük z) çıkan köşe: ağız içi ve burun deliği
    // köşeleri silüetin gerisinde kalır.
    let mut bins: BTreeMap<usize, u32> = BTreeMap::new();
    for &v in &candidates {
        let p = positions[v as usize];
        let key = ((y_hi - p[1]) / bin).floor() as usize;
        let slot = bins.entry(key).or_insert(v);
        let q = positions[*slot as usize];
        if p[2] > q[2] || (p[2] == q[2] && v < *slot) {
            *slot = v;
        }
    }
    let raw: Vec<(f64, f64, u32)> = bins
        .values()
        .map(|&v| (positions[v as usize][1], positions[v as usize][2], v))
        .collect();
    if raw.len() < 8 {
        return Err(err("profil çok seyrek"));
    }

    let top = raw[0].0;
    let bottom = raw[raw.len() - 1].0;
    let dy = (top - bottom) / (PROFILE_SAMPLES - 1) as f64;
    let mut y = Vec::with_capacity(PROFILE_SAMPLES);
    let mut z = Vec::with_capacity(PROFILE_SAMPLES);
    let mut vertex = Vec::with_capacity(PROFILE_SAMPLES);
    let mut seg = 0;
    for g in 0..PROFILE_SAMPLES {
        let yg = top - g as f64 * dy;
        while seg + 2 < raw.len() && raw[seg + 1].0 > yg {
            seg += 1;
        }
        let (y0, z0, v0) = raw[seg];
        let (y1, z1, v1) = raw[seg + 1];
        let t = if (y0 - y1).abs() > 1e-15 {
            ((y0 - yg) / (y0 - y1)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        y.push(yg);
        z.push(z0 + t * (z1 - z0));
        vertex.push(if t < 0.5 { v0 } else { v1 });
    }

    // Kapama (genişletme + aşındırma, ±1 örnek): tek kutuluk boşlukların
    // (ağız içi köşelerinin silüette bıraktığı çukurlar) kapanması.
    let dilated: Vec<f64> = (0..PROFILE_SAMPLES)
        .map(|i| {
            let (a, b) = (i.saturating_sub(1), (i + 1).min(PROFILE_SAMPLES - 1));
            z[a..=b].iter().copied().fold(f64::NEG_INFINITY, f64::max)
        })
        .collect();
    let z: Vec<f64> = (0..PROFILE_SAMPLES)
        .map(|i| {
            let (a, b) = (i.saturating_sub(1), (i + 1).min(PROFILE_SAMPLES - 1));
            dilated[a..=b].iter().copied().fold(f64::INFINITY, f64::min)
        })
        .collect();

    // 5 örneklik hareketli ortalama (kenarlarda kısalır).
    let zs: Vec<f64> = (0..PROFILE_SAMPLES)
        .map(|i| {
            let (a, b) = (i.saturating_sub(2), (i + 2).min(PROFILE_SAMPLES - 1));
            z[a..=b].iter().sum::<f64>() / (b - a + 1) as f64
        })
        .collect();

    Ok(Profile {
        y,
        z,
        zs,
        vertex,
        dy,
    })
}

fn centroid(mesh: &TriMesh, vertices: &[u32]) -> V3 {
    let mut sum = [0.0; 3];
    for &v in vertices {
        for (axis, value) in sum.iter_mut().enumerate() {
            *value += mesh.positions[v as usize][axis];
        }
    }
    let n = vertices.len().max(1) as f64;
    [sum[0] / n, sum[1] / n, sum[2] / n]
}

fn dist(a: V3, b: V3) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Hedefe en yakın köşe; `keep` koşulunu sağlayanlar arasından (yoksa `None`).
fn nearest_among(
    mesh: &TriMesh,
    pool: &[u32],
    target: V3,
    keep: impl Fn(V3) -> bool,
) -> Option<u32> {
    let mut best: Option<(f64, u32)> = None;
    for &v in pool {
        let p = mesh.positions[v as usize];
        if !keep(p) {
            continue;
        }
        let d = dist(p, target);
        if best.is_none_or(|(bd, _)| d < bd) {
            best = Some((d, v));
        }
    }
    best.map(|(_, v)| v)
}

/// Şablon mesh'inden anatomik noktaları bulur.
///
/// En büyük bağlı bileşen kafadır; kafa bileşeninin yarısından küçük, 20+
/// köşeli ve iki yanda birer tane olan diğer bileşenler göz küresi sayılır
/// (yoksa göz merkezleri burun köküne göre tahmin edilir). Mesh boşsa veya
/// profil yetersizse hata döner; panik üretmez.
pub fn detect_anatomy(mesh: &TriMesh) -> Result<Anatomy, TopologyError> {
    if mesh.positions.is_empty() || mesh.faces.is_empty() {
        return Err(err("mesh boş"));
    }
    let comps = components(mesh);
    let head_index =
        comps.iter().enumerate().fold(
            0,
            |best, (i, c)| if c.len() > comps[best].len() { i } else { best },
        );
    let head = &comps[head_index];
    if head.len() < 50 {
        return Err(err("kafa bileşeni çok küçük"));
    }

    let (xmin, xmax, ytop) = head.iter().fold(
        (f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY),
        |(lo, hi, top), &v| {
            let p = mesh.positions[v as usize];
            (lo.min(p[0]), hi.max(p[0]), top.max(p[1]))
        },
    );
    let width = xmax - xmin;
    if !width.is_finite() || width <= 0.0 {
        return Err(err("kafa genişliği geçersiz"));
    }

    let profile = build_profile(mesh, head, width)?;
    let n = profile.len();
    let span = profile.steps(0.02 * width).max(2);

    // Burun ucu: profilde en büyük z.
    let i_p = (0..n).fold(0, |best, i| {
        if profile.z[i] > profile.z[best] + 1e-12 {
            i
        } else {
            best
        }
    });

    // Nasion: burun ucunun üstünde en içbükey dönüş (sırt ile alın çizgisinin kesişimi).
    let nasion_window = profile.window_up(i_p, 0.12 * width, 0.35 * width, 1)?;
    let i_n = profile.argturn(nasion_window, span, true);
    // Glabella: nasion üstünde alın çıkıntısı.
    let glabella_window = profile.window_up(i_n, 0.08 * width, 0.18 * width, 0)?;
    let i_g = profile.argmax_z(glabella_window);

    // Subnasale: burun ucunun altında z düşüşünün yavaşladığı içbükey dönüş.
    let sn_window = profile.window_down(i_p, 0.04 * width, 0.11 * width)?;
    let i_s = profile.argturn(sn_window, span, true);
    // Üst dudak: subnasale altında en çıkık nokta.
    let ls_window = profile.window_down(i_s, 0.02 * width, 0.09 * width)?;
    let i_ls = profile.argmax_z(ls_window);
    // Pogonion: dudakların altında, alt dudak sulkusundan sonra en çıkık nokta.
    let (pg_lo, pg_hi) = profile.window_down(i_s, 0.20 * width, 0.34 * width)?;
    let pg_lo = pg_lo.max(i_ls + 4);
    if pg_lo >= n - 1 {
        return Err(err("profil çok kısa: çene noktası için yer kalmadı"));
    }
    let i_pg = profile.argmax_z((pg_lo, pg_hi.max(pg_lo)));
    // Alt dudak sulkusu: dudaklar ile pogonion arasındaki en geri nokta.
    let sul_lo = (i_ls + profile.steps(0.08 * width)).clamp(i_ls + 3, i_pg - 1);
    let sul_hi = i_pg
        .saturating_sub(profile.steps(0.03 * width))
        .clamp(sul_lo, i_pg - 1);
    let i_sul = profile.argmin_z((sul_lo, sul_hi));
    // Alt dudak: üst dudak ile sulkus arasındaki en çıkık nokta.
    let li_lo = (i_ls + profile.steps(0.03 * width)).clamp(i_ls + 2, i_sul - 1);
    let i_li = profile.argmax_z((li_lo, i_sul - 1));
    // Stomion: iki dudak arasındaki en geri nokta.
    let i_st = profile.argmin_z((i_ls + 1, i_li - 1));
    // Menton: pogonion altında yüzeyin neredeyse yatay (alta bakan) olduğu ilk nokta.
    let mn_end = (i_pg + profile.steps(0.25 * width)).min(n - 1);
    let mn_start = (i_pg + profile.steps(0.04 * width).max(1)).min(mn_end);
    let slope_span = span.max(2);
    let i_mn = (mn_start..=mn_end)
        .find(|&i| {
            let j = (i + slope_span).min(n - 1);
            j > i && (profile.zs[i] - profile.zs[j]) / ((j - i) as f64 * profile.dy) >= 2.0
        })
        .unwrap_or(mn_end);

    // Sırt ve kolumella: profil boyunca oranla.
    let between = |a: usize, b: usize, fraction: f64| -> usize {
        let offset = ((b as f64 - a as f64) * fraction).round() as isize;
        (a as isize + offset).clamp(0, n as isize - 1) as usize
    };
    let i_rh = between(i_p, i_n, 0.53);
    let i_sp = between(i_p, i_n, 0.27);
    let i_c = between(i_p, i_s, 0.5);

    let nasion = profile.point(i_n);
    let pronasale = profile.point(i_p);
    let subnasale = profile.point(i_s);
    let pogonion = profile.point(i_pg);
    let scale = dist(nasion, pogonion);
    if !scale.is_finite() || scale <= 0.0 {
        return Err(err("anatomik ölçek geçersiz"));
    }

    // Alar noktalar: burun ucu ile subnasale arası yükseklik bandında, burun
    // yüzeyinde (z >= subnasale.z) en yan köşeler.
    let d = pronasale[1] - subnasale[1];
    let (band_lo, band_hi) = (subnasale[1] + 0.10 * d, pronasale[1] - 0.20 * d);
    let alar_pool: Vec<u32> = head
        .iter()
        .copied()
        .filter(|&v| {
            let p = mesh.positions[v as usize];
            p[1] >= band_lo && p[1] <= band_hi && p[2] >= subnasale[2]
        })
        .collect();
    let extreme = |left: bool| -> Option<V3> {
        alar_pool
            .iter()
            .map(|&v| mesh.positions[v as usize])
            .filter(|p| if left { p[0] > 0.0 } else { p[0] < 0.0 })
            .max_by(|a, b| {
                let (ka, kb) = (a[0].abs(), b[0].abs());
                ka.total_cmp(&kb)
            })
    };
    let fallback_x = 0.07 * width;
    let mid_y = 0.5 * (band_lo + band_hi);
    let mid_z = 0.5 * (pronasale[2] + subnasale[2]);
    let alar_left = extreme(true).unwrap_or([fallback_x, mid_y, mid_z]);
    let alar_right = extreme(false).unwrap_or([-fallback_x, mid_y, mid_z]);
    let crease = |alar: V3, sign: f64| {
        [
            alar[0] + sign * 0.10 * d,
            alar[1] - 0.15 * d,
            alar[2] - 0.50 * d,
        ]
    };

    // Gözler: kafadan küçük, iki yanda birer bileşen.
    let eye_candidates: Vec<&Vec<u32>> = comps
        .iter()
        .enumerate()
        .filter(|&(i, c)| i != head_index && c.len() >= 20 && c.len() * 2 <= head.len())
        .map(|(_, c)| c)
        .collect();
    let left_ball: Vec<&&Vec<u32>> = eye_candidates
        .iter()
        .filter(|c| centroid(mesh, c)[0] > 0.0)
        .collect();
    let right_ball: Vec<&&Vec<u32>> = eye_candidates
        .iter()
        .filter(|c| centroid(mesh, c)[0] < 0.0)
        .collect();
    let eyes_detected = left_ball.len() == 1 && right_ball.len() == 1;

    let (eye_center_left, eye_center_right, left_eye_ball, right_eye_ball);
    let (left_eye_vertex, right_eye_vertex);
    let front_pole = |ball: &[u32]| -> u32 {
        ball.iter().copied().fold(ball[0], |best, v| {
            if mesh.positions[v as usize][2] > mesh.positions[best as usize][2] {
                v
            } else {
                best
            }
        })
    };
    if eyes_detected {
        left_eye_ball = left_ball[0].to_vec();
        right_eye_ball = right_ball[0].to_vec();
        eye_center_left = centroid(mesh, &left_eye_ball);
        eye_center_right = centroid(mesh, &right_eye_ball);
        left_eye_vertex = front_pole(&left_eye_ball);
        right_eye_vertex = front_pole(&right_eye_ball);
    } else {
        left_eye_ball = Vec::new();
        right_eye_ball = Vec::new();
        let ex = 0.14 * width;
        let surface_z = profile.z[i_n];
        eye_center_left = [ex, nasion[1], surface_z - 0.20 * scale];
        eye_center_right = [-ex, nasion[1], surface_z - 0.20 * scale];
        let pick = |sign: f64| -> Result<u32, TopologyError> {
            let target = [sign * ex, nasion[1], surface_z];
            nearest_among(mesh, head, target, |p| p[0] * sign >= 0.5 * ex)
                .ok_or_else(|| err("göz referans köşesi bulunamadı"))
        };
        left_eye_vertex = pick(1.0)?;
        right_eye_vertex = pick(-1.0)?;
    }

    Ok(Anatomy {
        glabella: profile.point(i_g),
        nasion,
        rhinion: profile.point(i_rh),
        supratip: profile.point(i_sp),
        pronasale,
        columella: profile.point(i_c),
        subnasale,
        labrale_superius: profile.point(i_ls),
        stomion: profile.point(i_st),
        labrale_inferius: profile.point(i_li),
        pogonion,
        menton: profile.point(i_mn),
        alar_left,
        alar_right,
        alar_crease_left: crease(alar_left, 1.0),
        alar_crease_right: crease(alar_right, -1.0),
        eye_center_left,
        eye_center_right,
        eyes_detected,
        left_eye_ball,
        right_eye_ball,
        nose_tip_vertex: profile.vertex[i_p],
        pogonion_vertex: profile.vertex[i_pg],
        left_eye_vertex,
        right_eye_vertex,
        scale,
        head_width: width,
        head_top_y: ytop,
    })
}
