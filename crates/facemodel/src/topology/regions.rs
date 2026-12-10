//! Bölge kümeleri: burun, dudak, gözler, saçlı deri, ön yüz ve boyun.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use naso_mesh::TriMesh;

use crate::topology::anatomy::Anatomy;
use crate::topology::error::TopologyError;

/// Sözleşmede tanımlı bölge adları.
pub const REGION_NAMES: [&str; 7] = [
    "nose",
    "lips",
    "left_eye",
    "right_eye",
    "scalp",
    "face",
    "neck",
];

/// Eksen hizalı elipsoit; `center` merkez, `radii` yarıçaplar (metre).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ellipsoid {
    /// Merkez koordinatı.
    pub center: [f64; 3],
    /// Eksen yarıçapları.
    pub radii: [f64; 3],
}

impl Ellipsoid {
    /// Nokta elipsoidin içinde veya yüzeyinde mi?
    fn contains(&self, point: [f64; 3]) -> bool {
        let mut sum = 0.0;
        for axis in 0..3 {
            let radius = self.radii[axis].abs().max(f64::EPSILON);
            let delta = (point[axis] - self.center[axis]) / radius;
            sum += delta * delta;
        }
        sum <= 1.0
    }
}

/// Yarı-uzay: `dot(normal, point) >= offset` ise içeride.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HalfSpace {
    /// Yarı-uzayın içe bakan normali.
    pub normal: [f64; 3],
    /// Eşik değeri.
    pub offset: f64,
}

impl HalfSpace {
    /// Nokta yarı-uzayın içinde mi?
    fn contains(&self, point: [f64; 3]) -> bool {
        let dot = self.normal[0] * point[0] + self.normal[1] * point[1] + self.normal[2] * point[2];
        dot >= self.offset
    }
}

/// Tek bir bölgenin kuralı: elipsoitlerin birleşimi, isteğe bağlı yarı-uzayla
/// kesiştirilir.
///
/// Elipsoit listesi boşsa birleşim "tüm köşeler" sayılır; yarı-uzay yoksa
/// kesişim kısıtı yoktur. İkisi de boşsa bölge tüm köşeleri seçer.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegionRule {
    /// Bölgeyi oluşturan elipsoitler.
    pub ellipsoids: Vec<Ellipsoid>,
    /// İsteğe bağlı kesişim yarı-uzayı (ör. `z >= 0` ön taraf).
    pub halfspace: Option<HalfSpace>,
}

impl RegionRule {
    /// Nokta bu kurala göre bölgede mi?
    fn contains(&self, point: [f64; 3]) -> bool {
        let in_ellipsoid = self.ellipsoids.is_empty()
            || self
                .ellipsoids
                .iter()
                .any(|ellipsoid| ellipsoid.contains(point));
        let in_halfspace = self
            .halfspace
            .is_none_or(|halfspace| halfspace.contains(point));
        in_ellipsoid && in_halfspace
    }
}

/// Bölge başına kural seti.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RegionSpec {
    /// Bölge adı → kural.
    pub regions: BTreeMap<String, RegionRule>,
}

impl RegionSpec {
    /// Şablonun sınır kutusuna göre oranlarla makul bir varsayılan spec üretir.
    ///
    /// Bu spec sentetik `tiny_model` için tasarlanmıştır; gerçek FLAME 2023 Open
    /// geldiğinde ilk taslak olarak aynı oranlar kullanılabilir.
    pub fn synthetic_default(mesh: &TriMesh) -> Self {
        let (min, max) = match mesh.bounding_box() {
            Some(bounds) => bounds,
            None => {
                return Self::default();
            }
        };
        let size = [max[0] - min[0], max[1] - min[1], max[2] - min[2]];
        let center = [
            (min[0] + max[0]) * 0.5,
            (min[1] + max[1]) * 0.5,
            (min[2] + max[2]) * 0.5,
        ];

        let ellipsoid = |center: [f64; 3], radii: [f64; 3]| Ellipsoid { center, radii };
        let front = HalfSpace {
            normal: [0.0, 0.0, 1.0],
            offset: center[2],
        };

        let mut regions = BTreeMap::new();

        // Ön yüz: tüm kafa elipsoidi ∩ z >= merkez.
        regions.insert(
            "face".to_owned(),
            RegionRule {
                ellipsoids: vec![ellipsoid(
                    center,
                    [size[0] * 0.75, size[1] * 0.75, size[2] * 0.75],
                )],
                halfspace: Some(front),
            },
        );

        // Burun: ön ortada küçük elipsoit.
        regions.insert(
            "nose".to_owned(),
            RegionRule {
                ellipsoids: vec![ellipsoid(
                    [center[0], center[1], max[2] - 0.10 * size[2]],
                    [size[0] * 0.18, size[1] * 0.14, size[2] * 0.20],
                )],
                halfspace: Some(front),
            },
        );

        // Dudaklar: burnun biraz altında, ön ortada.
        regions.insert(
            "lips".to_owned(),
            RegionRule {
                ellipsoids: vec![ellipsoid(
                    [
                        center[0],
                        center[1] - 0.18 * size[1],
                        max[2] - 0.10 * size[2],
                    ],
                    [size[0] * 0.18, size[1] * 0.11, size[2] * 0.16],
                )],
                halfspace: Some(front),
            },
        );

        let eye = |sign: f64| RegionRule {
            ellipsoids: vec![ellipsoid(
                [
                    center[0] + sign * 0.28 * size[0],
                    center[1] + 0.13 * size[1],
                    max[2] - 0.12 * size[2],
                ],
                [size[0] * 0.14, size[1] * 0.10, size[2] * 0.16],
            )],
            halfspace: Some(front),
        };
        regions.insert("left_eye".to_owned(), eye(1.0));
        regions.insert("right_eye".to_owned(), eye(-1.0));

        // Saçlı deri: üst kapak.
        regions.insert(
            "scalp".to_owned(),
            RegionRule {
                ellipsoids: Vec::new(),
                halfspace: Some(HalfSpace {
                    normal: [0.0, 1.0, 0.0],
                    offset: min[1] + 0.68 * size[1],
                }),
            },
        );

        // Boyun: alt kapak.
        let neck_threshold = min[1] + 0.25 * size[1];
        regions.insert(
            "neck".to_owned(),
            RegionRule {
                ellipsoids: Vec::new(),
                halfspace: Some(HalfSpace {
                    normal: [0.0, -1.0, 0.0],
                    offset: -neck_threshold,
                }),
            },
        );

        Self { regions }
    }
}

impl RegionSpec {
    /// Anatomik noktalara göre konumlanan elipsoitlerle bölge kuralları üretir.
    ///
    /// Boyutlar `anatomy.scale` (nasion–pogonion) ile ölçeklenir; göz küresi
    /// bileşenleri `left_eye`/`right_eye` bölgelerinin içinde kalacak kadar
    /// geniş tutulur. `nose ⊆ face` yapıdan sağlanır (yüz elipsoitleri burun
    /// elipsoidini de içerir, ikisinin yarı-uzayı aynıdır).
    pub fn from_anatomy(mesh: &TriMesh, anatomy: &Anatomy) -> Self {
        let scale = anatomy.scale;
        let ellipsoid = |center: [f64; 3], radii: [f64; 3]| Ellipsoid { center, radii };
        let (zmin, zmax) = mesh
            .positions
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p[2]), hi.max(p[2]))
            });
        let nasion = anatomy.nasion;
        let tip = anatomy.pronasale;
        let sn = anatomy.subnasale;

        // Yüz: alın çizgisinden mentona, koronal kesimin önünde.
        let z_cut = (nasion[2] - 0.5 * scale).max(zmin);
        let front = HalfSpace {
            normal: [0.0, 0.0, 1.0],
            offset: z_cut,
        };
        let face_top = nasion[1] + 0.70 * scale;
        let face_bottom = anatomy.menton[1] - 0.02 * scale;
        let face_center = [
            0.0,
            0.5 * (face_top + face_bottom),
            0.5 * (z_cut + zmax.max(tip[2])),
        ];
        let face_radii = [
            0.46 * anatomy.head_width,
            0.5 * (face_top - face_bottom),
            0.55 * (zmax.max(tip[2]) - z_cut),
        ];

        // Burun: nasion ile subnasale arası, alar genişliğine göre.
        let half_alar = 0.5 * (anatomy.alar_left[0] - anatomy.alar_right[0]).abs();
        let nose_ellipsoid = ellipsoid(
            [0.0, 0.5 * (nasion[1] + sn[1]), tip[2] - 0.15 * scale],
            [
                1.35 * half_alar.max(0.1 * scale),
                0.5 * (nasion[1] - sn[1]).abs() + 0.03 * scale,
                0.20 * scale + 0.5 * (tip[2] - sn[2]).abs(),
            ],
        );
        let mut regions = BTreeMap::new();
        regions.insert(
            "face".to_owned(),
            RegionRule {
                ellipsoids: vec![ellipsoid(face_center, face_radii), nose_ellipsoid],
                halfspace: Some(front),
            },
        );
        regions.insert(
            "nose".to_owned(),
            RegionRule {
                ellipsoids: vec![nose_ellipsoid],
                halfspace: Some(front),
            },
        );

        // Dudaklar: üst/alt dudak ve ağız köşeleri.
        let lip_top = anatomy.labrale_superius[1];
        let lip_bottom = anatomy.labrale_inferius[1];
        regions.insert(
            "lips".to_owned(),
            RegionRule {
                ellipsoids: vec![ellipsoid(
                    [0.0, anatomy.stomion[1], anatomy.stomion[2] - 0.12 * scale],
                    [
                        0.30 * scale,
                        0.5 * (lip_top - lip_bottom).abs() + 0.07 * scale,
                        0.20 * scale,
                    ],
                )],
                halfspace: Some(front),
            },
        );

        // Gözler: göz merkezi etrafında; göz küresi ve göz çevresi.
        let eye = |center: [f64; 3]| {
            let sign = if center[0] >= 0.0 { 1.0 } else { -1.0 };
            let half_gap = center[0].abs().max(0.1 * scale);
            RegionRule {
                ellipsoids: vec![ellipsoid(
                    [sign * half_gap, center[1], center[2] + 0.12 * scale],
                    [0.65 * half_gap, 0.18 * scale, 0.28 * scale],
                )],
                halfspace: None,
            }
        };
        regions.insert("left_eye".to_owned(), eye(anatomy.eye_center_left));
        regions.insert("right_eye".to_owned(), eye(anatomy.eye_center_right));

        // Saçlı deri: alın saç çizgisinden kafa tepesi, arka kafa ve şakaklar
        // üzerinden ense hizasına inen bölge; boyun ve omuzların üstünde biter.
        //
        // Saç çizgisi düzlemi: alın tarafında glabella'nın ~0.55 ölçek yukarısından
        // (yaklaşık 45–60 mm) geçer, arkada z azaldıkça y eşiği düşer (ense).
        // Elipsoit saçlı deri hacmini sarar; boyun, omuz ve yüz yüzeyini dışarıda
        // bırakır. Böylece `face ∩ scalp = ∅` olur (yüz bölgesi `z` eşiğinin önünde).
        // Modelde ayrı kulak bölgesi/landmark olmadığından "kulak üstü" sınırı
        // saç çizgisi düzleminin şakak hizasıyla yaklaşıklanır.
        let hairline_slope = 0.85;
        let hairline_y = anatomy.glabella[1] + 0.55 * scale;
        let hairline_z = nasion[2] - 0.18 * scale;
        let skull_top = anatomy.head_top_y + 0.03 * scale;
        let skull_bottom = anatomy.menton[1] + 0.5 * scale;
        regions.insert(
            "scalp".to_owned(),
            RegionRule {
                ellipsoids: vec![ellipsoid(
                    [0.0, 0.5 * (skull_top + skull_bottom), -0.45 * scale],
                    [
                        0.58 * anatomy.head_width,
                        0.5 * (skull_top - skull_bottom).max(0.1 * scale),
                        1.25 * scale,
                    ],
                )],
                halfspace: Some(HalfSpace {
                    normal: [0.0, hairline_slope, -1.0],
                    offset: hairline_slope * hairline_y - hairline_z,
                }),
            },
        );

        // Boyun: çenenin altından aşağısı.
        let neck_threshold = anatomy.menton[1] - 0.04 * scale;
        regions.insert(
            "neck".to_owned(),
            RegionRule {
                ellipsoids: Vec::new(),
                halfspace: Some(HalfSpace {
                    normal: [0.0, -1.0, 0.0],
                    offset: -neck_threshold,
                }),
            },
        );

        Self { regions }
    }
}

/// Sıralı, tekrarsız bölge kümeleri.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Regions {
    /// Köşe sayısı `N`.
    pub vertex_count: usize,
    /// Bölge adı → artan sıralı, tekrarsız köşe indeksleri.
    pub sets: BTreeMap<String, Vec<u32>>,
}

impl Regions {
    /// Bölgenin köşe maskesi; bölge yoksa `None`.
    pub fn mask(&self, name: &str) -> Option<Vec<bool>> {
        let set = self.sets.get(name)?;
        let mut mask = vec![false; self.vertex_count];
        for &index in set {
            if let Some(slot) = mask.get_mut(index as usize) {
                *slot = true;
            }
        }
        Some(mask)
    }

    /// Üç köşesi de bölgede olan yüzlerin maskesi; bölge yoksa `None`.
    pub fn face_mask(&self, mesh: &TriMesh, name: &str) -> Option<Vec<bool>> {
        let mask = self.mask(name)?;
        Some(
            mesh.faces
                .iter()
                .map(|&[a, b, c]| mask[a as usize] && mask[b as usize] && mask[c as usize])
                .collect(),
        )
    }

    /// Bölgeyi mesh komşuluğunda `rings` halka genişletir.
    ///
    /// Bölge yoksa hiçbir şey yapmaz. Sonuç sıralı ve tekrarsızdır; mevcut
    /// kümenin üst kümesidir.
    pub fn grow(&mut self, mesh: &TriMesh, name: &str, rings: usize) {
        if rings == 0 {
            return;
        }
        let Some(current) = self.sets.get(name).cloned() else {
            return;
        };
        let neighbors = mesh.vertex_neighbors();
        let mut visited: BTreeSet<u32> = current.iter().copied().collect();
        let mut frontier: VecDeque<(u32, usize)> =
            current.iter().map(|&index| (index, 0_usize)).collect();

        while let Some((index, depth)) = frontier.pop_front() {
            if depth >= rings {
                continue;
            }
            for &next in &neighbors[index as usize] {
                if visited.insert(next) {
                    frontier.push_back((next, depth + 1));
                }
            }
        }

        self.sets
            .insert(name.to_owned(), visited.into_iter().collect());
    }

    /// Bölge kümesini doğrular.
    ///
    /// - Her indeks `vertex_count` altında.
    /// - Her liste artan sıralı ve tekrarsız.
    /// - `nose ⊆ face`.
    /// - `left_eye` ve `right_eye` ayrık.
    pub fn validate(&self) -> Result<(), TopologyError> {
        for (name, set) in &self.sets {
            let mut previous: Option<u32> = None;
            for &index in set {
                if index as usize >= self.vertex_count {
                    return Err(TopologyError::Region {
                        reason: format!(
                            "{name}: indeks {index} aralık dışında (köşe sayısı: {})",
                            self.vertex_count
                        ),
                    });
                }
                if let Some(previous) = previous
                    && index <= previous
                {
                    return Err(TopologyError::Region {
                        reason: format!(
                            "{name}: liste artan sıralı ve tekrarsız değil ({previous} → {index})"
                        ),
                    });
                }
                previous = Some(index);
            }
        }

        if let Some(nose) = self.sets.get("nose") {
            let face: BTreeSet<u32> = self
                .sets
                .get("face")
                .map(|set| set.iter().copied().collect())
                .unwrap_or_default();
            if let Some(missing) = nose.iter().find(|index| !face.contains(index)) {
                return Err(TopologyError::Region {
                    reason: format!("nose ⊆ face değil: {missing} face kümesinde yok"),
                });
            }
        }

        if let (Some(left), Some(right)) = (self.sets.get("left_eye"), self.sets.get("right_eye")) {
            let right_set: BTreeSet<u32> = right.iter().copied().collect();
            if let Some(common) = left.iter().find(|index| right_set.contains(index)) {
                return Err(TopologyError::Region {
                    reason: format!("left_eye ve right_eye ayrık değil: {common} ortak"),
                });
            }
        }

        Ok(())
    }
}

/// Geometriden bölge kümelerini üretir.
///
/// Her bölge için kural uygulanır; indeksler artan sıralı ve tekrarsızdır.
pub fn regions_from_geometry(mesh: &TriMesh, spec: &RegionSpec) -> Regions {
    let mut sets = BTreeMap::new();
    for (name, rule) in &spec.regions {
        let indices: Vec<u32> = mesh
            .positions
            .iter()
            .enumerate()
            .filter_map(|(index, &position)| rule.contains(position).then_some(index as u32))
            .collect();
        sets.insert(name.clone(), indices);
    }
    Regions {
        vertex_count: mesh.positions.len(),
        sets,
    }
}
