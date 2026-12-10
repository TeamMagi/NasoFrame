//! Sentetik modele göre varsayılan rig üretimi.
//!
//! Ölçüm noktaları, `nose_tip` referans köşesine göre ölçülü ofsetlerle seçilen
//! hedef konumların şablon yüzeyine izdüşürülmesiyle bulunur (eksen kuralı:
//! +Y yukarı, +Z ileri, +X kişinin solu). Araç ağırlıkları burun bölgesi + 2
//! halka içinde, çekirdekten kenar uzunluklu Dijkstra mesafesiyle smoothstep
//! düşüşle üretilir. Her şey deterministiktir.

use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap};

use super::geometry::{V3, add, bary_point, closest_bary, dist, dist_to_segment};
use super::{
    AxisDef, PivotDef, Rig, RigError, SCHEMA_VERSION, SurfacePoint, ToolDef, Unit, ZONE_RINGS,
};
use crate::FaceModel;
use crate::topology::anatomy::REFERENCE_SCALE;
use crate::topology::{Anatomy, Regions, TopologyFile, template_hash};

/// Sentetik şablonun referans kafa yüksekliği (m); ofsetler buna göre ölçeklenir.
const REFERENCE_HEIGHT: f64 = 0.22;

fn build_err(reason: impl Into<String>) -> RigError {
    RigError::Build {
        reason: reason.into(),
    }
}

/// Şablon yüzeyindeki en yakın noktayı bulur (ilk en yakın yüz kazanır).
fn project(model: &FaceModel, target: V3) -> SurfacePoint {
    let positions = model.template();
    let mut best = (f64::INFINITY, 0_u32, [1.0, 0.0, 0.0]);
    for (index, face) in model.faces().iter().enumerate() {
        let [a, b, c] = face.map(|v| positions[v as usize]);
        let bary = closest_bary(target, a, b, c);
        let d = dist(target, bary_point(a, b, c, bary));
        if d < best.0 {
            best = (d, index as u32, bary);
        }
    }
    SurfacePoint {
        face: best.1,
        bary: best.2,
        vertices: model.faces()[best.1 as usize],
    }
}

/// Barycentric ağırlığı en büyük köşeye oturtur.
fn snap_to_vertex(mut point: SurfacePoint) -> SurfacePoint {
    let mut best = 0;
    for i in 1..3 {
        if point.bary[i] > point.bary[best] {
            best = i;
        }
    }
    point.bary = [0.0; 3];
    point.bary[best] = 1.0;
    point
}

fn landmark_position(model: &FaceModel, point: &SurfacePoint) -> V3 {
    let p = model.template();
    let [a, b, c] = point.vertices.map(|v| p[v as usize]);
    bary_point(a, b, c, point.bary)
}

/// Çok kaynaklı Dijkstra (kenar uzunluğu); yalnız `zone` içinde yayılır.
fn geodesic(positions: &[V3], neighbors: &[Vec<u32>], zone: &[bool], sources: &[u32]) -> Vec<f64> {
    let mut best = vec![f64::INFINITY; positions.len()];
    let mut heap = BinaryHeap::new();
    for &s in sources {
        if zone[s as usize] && best[s as usize] > 0.0 {
            best[s as usize] = 0.0;
            heap.push(Reverse((0.0_f64.to_bits(), s)));
        }
    }
    while let Some(Reverse((bits, u))) = heap.pop() {
        let d = f64::from_bits(bits);
        if d > best[u as usize] {
            continue;
        }
        for &v in &neighbors[u as usize] {
            if !zone[v as usize] {
                continue;
            }
            let nd = d + dist(positions[u as usize], positions[v as usize]);
            if nd < best[v as usize] {
                best[v as usize] = nd;
                heap.push(Reverse((nd.to_bits(), v)));
            }
        }
    }
    best
}

/// `1 - smoothstep(d / falloff)`; çekirdekte 1, `falloff` ve ötesinde 0.
fn falloff_weight(d: f64, falloff: f64) -> f64 {
    let t = (d / falloff).clamp(0.0, 1.0);
    1.0 - t * t * (3.0 - 2.0 * t)
}

struct Context<'a> {
    positions: &'a [V3],
    neighbors: Vec<Vec<u32>>,
    zone: Vec<bool>,
}

impl Context<'_> {
    /// Çekirdek köşelerinden ağırlıklı (artan sıralı) köşe/ağırlık listesi üretir.
    fn weights(&self, core: &[u32], falloff: f64, exclude: &[u32]) -> (Vec<u32>, Vec<f64>) {
        let d = geodesic(self.positions, &self.neighbors, &self.zone, core);
        let mut vertices = Vec::new();
        let mut weights = Vec::new();
        for (index, &distance) in d.iter().enumerate() {
            let w = falloff_weight(distance, falloff);
            if distance.is_finite() && w > 0.0 && !exclude.contains(&(index as u32)) {
                vertices.push(index as u32);
                weights.push(w);
            }
        }
        (vertices, weights)
    }

    /// Bölgedeki, `keep` koşulunu sağlayan köşeler.
    fn select(&self, keep: impl Fn(V3) -> bool) -> Vec<u32> {
        (0..self.positions.len() as u32)
            .filter(|&i| self.zone[i as usize] && keep(self.positions[i as usize]))
            .collect()
    }
}

impl Rig {
    /// Sentetik model için varsayılan rig üretir.
    ///
    /// `topo`, `model` ile uyumlu olmalıdır (`nose` bölgesi ve `nose_tip`
    /// referansı kullanılır). Sonuç `validate_against(model)` geçer.
    pub fn build_synthetic(model: &FaceModel, topo: &TopologyFile) -> Result<Rig, RigError> {
        topo.validate_against(model)
            .map_err(|e| build_err(format!("topoloji dosyası modelle uyuşmuyor: {e}")))?;

        let positions = model.template();
        let (min_y, max_y) = positions
            .iter()
            .fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), p| {
                (lo.min(p[1]), hi.max(p[1]))
            });
        let height = max_y - min_y;
        if !height.is_finite() || height <= 0.0 {
            return Err(build_err("kafa yüksekliği geçersiz"));
        }
        let k = height / REFERENCE_HEIGHT;

        // Ölçüm noktaları: burun ucundan ölçülü ofsetlerle hedef, sonra izdüşüm.
        let tip_vertex = topo.reference_vertices.nose_tip;
        let tip = *positions
            .get(tip_vertex as usize)
            .ok_or_else(|| build_err("nose_tip köşesi aralık dışında"))?;
        let at = |dx: f64, dy: f64| add(tip, [dx * k, dy * k, 0.0]);

        let mut landmarks: BTreeMap<String, SurfacePoint> = BTreeMap::new();
        let mut put = |name: &str, point: SurfacePoint| {
            landmarks.insert(name.to_owned(), point);
        };
        put("pronasale", project(model, tip));
        put("glabella", project(model, at(0.0, 0.040)));
        put("nasion", project(model, at(0.0, 0.030)));
        put("rhinion", project(model, at(0.0, 0.016)));
        put("supratip", project(model, at(0.0, 0.008)));
        put("columella", project(model, at(0.0, -0.013)));
        // Pivot olduğu için bir köşeye oturur (tip_rotation'da sabit kalması için).
        put("subnasale", snap_to_vertex(project(model, at(0.0, -0.026))));
        put("labrale_superius", project(model, at(0.0, -0.045)));
        put("alar_left", project(model, at(0.013, -0.010)));
        put("alar_right", project(model, at(-0.013, -0.010)));
        put("alar_crease_left", project(model, at(0.017, -0.014)));
        put("alar_crease_right", project(model, at(-0.017, -0.014)));

        assemble(model, topo, landmarks, k)
    }

    /// Anatomik noktalara ([`detect_anatomy`](crate::topology::detect_anatomy))
    /// göre rig üretir; gerçek FLAME 2023 Open için kullanılır.
    ///
    /// Ölçüm noktaları anatomik konumların şablon yüzeyine izdüşürülmesiyle
    /// bulunur; araç çekirdekleri ve düşüş yarıçapları `anatomy.scale`
    /// (nasion–pogonion, 0.10 m'ye göre) ile ölçeklenir. Sözleşme
    /// ([`Rig::build_synthetic`] ile aynı şema, adlar ve araçlar) değişmez.
    pub fn build_from_anatomy(
        model: &FaceModel,
        topo: &TopologyFile,
        anatomy: &Anatomy,
    ) -> Result<Rig, RigError> {
        topo.validate_against(model)
            .map_err(|e| build_err(format!("topoloji dosyası modelle uyuşmuyor: {e}")))?;
        if !anatomy.scale.is_finite() || anatomy.scale <= 0.0 {
            return Err(build_err("anatomik ölçek geçersiz"));
        }
        let k = anatomy.scale / REFERENCE_SCALE;

        let mut landmarks: BTreeMap<String, SurfacePoint> = BTreeMap::new();
        let mut put = |name: &str, target: V3| {
            landmarks.insert(name.to_owned(), project(model, target));
        };
        put("pronasale", anatomy.pronasale);
        put("glabella", anatomy.glabella);
        put("nasion", anatomy.nasion);
        put("rhinion", anatomy.rhinion);
        put("supratip", anatomy.supratip);
        put("columella", anatomy.columella);
        put("labrale_superius", anatomy.labrale_superius);
        put("alar_left", anatomy.alar_left);
        put("alar_right", anatomy.alar_right);
        put("alar_crease_left", anatomy.alar_crease_left);
        put("alar_crease_right", anatomy.alar_crease_right);
        // Pivot olduğu için bir köşeye oturur (tip_rotation'da sabit kalması için).
        let subnasale = snap_to_vertex(project(model, anatomy.subnasale));
        landmarks.insert("subnasale".to_owned(), subnasale);

        assemble(model, topo, landmarks, k)
    }
}

/// Ölçüm noktaları ve ölçekten (`k`) araçları kurar ve rig'i doğrular.
fn assemble(
    model: &FaceModel,
    topo: &TopologyFile,
    landmarks: BTreeMap<String, SurfacePoint>,
    k: f64,
) -> Result<Rig, RigError> {
    let positions = model.template();

    let lm = |name: &str| landmark_position(model, &landmarks[name]);
    let face_vertices = |name: &str| landmarks[name].vertices.to_vec();

    // Bölge: burun + halkalar.
    let mut regions = Regions {
        vertex_count: positions.len(),
        sets: topo.regions.clone(),
    };
    if regions.sets.get("nose").is_none_or(|n| n.is_empty()) {
        return Err(build_err("nose bölgesi yok veya boş"));
    }
    let mesh = model.template_mesh();
    regions.grow(&mesh, "nose", ZONE_RINGS);
    let zone = regions
        .mask("nose")
        .ok_or_else(|| build_err("nose maskesi üretilemedi"))?;
    let ctx = Context {
        positions,
        neighbors: mesh.vertex_neighbors(),
        zone,
    };

    let (nasion, rhinion) = (lm("nasion"), lm("rhinion"));
    let pronasale = lm("pronasale");
    let (alar_left, alar_right) = (lm("alar_left"), lm("alar_right"));
    let r = |x: f64| x * k;

    let tip_core = {
        let mut core = ctx.select(|p| dist(p, pronasale) <= r(0.010));
        core.extend(face_vertices("pronasale"));
        core
    };
    let mut tools = Vec::new();
    let mut add_tool = |name: &str,
                        unit: Unit,
                        min: f64,
                        max: f64,
                        (vertices, weights): (Vec<u32>, Vec<f64>),
                        pivot: PivotDef,
                        axis: AxisDef|
     -> Result<(), RigError> {
        if vertices.is_empty() {
            return Err(build_err(format!("{name}: kontrol köşesi bulunamadı")));
        }
        tools.push(ToolDef {
            name: name.to_owned(),
            unit,
            min,
            max,
            vertices,
            weights,
            pivot,
            axis,
        });
        Ok(())
    };
    let landmark_pivot = |name: &str| PivotDef::Landmark(name.to_owned());

    let hump_core = ctx.select(|p| dist_to_segment(p, nasion, rhinion) <= r(0.010));
    add_tool(
        "dorsal_hump",
        Unit::Mm,
        -4.0,
        2.0,
        ctx.weights(&hump_core, r(0.030), &[]),
        landmark_pivot("rhinion"),
        AxisDef::Normal,
    )?;
    add_tool(
        "tip_projection",
        Unit::Mm,
        -3.0,
        3.0,
        ctx.weights(&tip_core, r(0.030), &[]),
        landmark_pivot("pronasale"),
        AxisDef::Fixed([0.0, 0.0, 1.0]),
    )?;
    // Pivot (subnasale) köşesi hareket etmez: araç köşelerinden çıkarılır.
    let pivot_vertices: Vec<u32> = {
        let s = &landmarks["subnasale"];
        (0..3)
            .filter(|&i| s.bary[i] > 1e-9)
            .map(|i| s.vertices[i])
            .collect()
    };
    add_tool(
        "tip_rotation",
        Unit::Deg,
        -10.0,
        15.0,
        ctx.weights(&tip_core, r(0.035), &pivot_vertices),
        landmark_pivot("subnasale"),
        AxisDef::LateralX,
    )?;
    // Simetrik çekirdek: köşeler orta hatta göre yansıtılıp tek bir alar referansına
    // bakılır (üçgenleme simetrik olmasa da iki taraf aynı çekirdeği alır).
    let middle = 0.5 * (alar_left[0] + alar_right[0]);
    let alar_ref = [
        middle + 0.5 * (alar_left[0] - alar_right[0]),
        0.5 * (alar_left[1] + alar_right[1]),
        0.5 * (alar_left[2] + alar_right[2]),
    ];
    let alar_core = ctx.select(|p| {
        let mirrored = [middle + (p[0] - middle).abs(), p[1], p[2]];
        dist(mirrored, alar_ref) <= r(0.020)
    });
    add_tool(
        "alar_width",
        Unit::Mm,
        -4.0,
        2.0,
        ctx.weights(&alar_core, r(0.025), &[]),
        PivotDef::Centroid,
        AxisDef::LateralX,
    )?;
    let (band_lo, band_hi) = (rhinion[1] - r(0.006), nasion[1] + r(0.006));
    let bridge_core = ctx.select(|p| p[1] >= band_lo && p[1] <= band_hi);
    add_tool(
        "bridge_width",
        Unit::Mm,
        -3.0,
        2.0,
        ctx.weights(&bridge_core, r(0.020), &[]),
        PivotDef::Centroid,
        AxisDef::LateralX,
    )?;
    add_tool(
        "nose_length",
        Unit::Mm,
        -4.0,
        4.0,
        ctx.weights(&tip_core, r(0.045), &[]),
        landmark_pivot("nasion"),
        AxisDef::Between {
            from: "nasion".to_owned(),
            to: "pronasale".to_owned(),
        },
    )?;

    let rig = Rig {
        schema_version: SCHEMA_VERSION,
        template_hash: template_hash(model),
        landmarks,
        tools,
    };
    rig.validate_against(model)?;
    Ok(rig)
}
