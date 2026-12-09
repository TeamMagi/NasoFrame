//! Bölge kümeleri: burun, dudak, gözler, saçlı deri, ön yüz ve boyun.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use naso_mesh::TriMesh;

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
