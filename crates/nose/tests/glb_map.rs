//! Dikiş kopyaları, f32 bit koruma ve eksik köşe kuralları.

use naso_nose::{
    AxisDef, GlbMap, MAX_RIG_VERTICES, NoseEngine, PivotDef, REQUIRED_LANDMARKS, Rig, SurfacePoint,
    ToolDef, ToolEdit, Unit,
};

fn rig() -> Rig {
    Rig {
        schema_version: 1,
        template_hash: String::new(),
        landmarks: REQUIRED_LANDMARKS
            .iter()
            .enumerate()
            .map(|(i, &name)| {
                (
                    name.to_owned(),
                    SurfacePoint {
                        face: 0,
                        bary: [1.0, 0.0, 0.0],
                        vertices: [i as u32; 3],
                    },
                )
            })
            .collect(),
        tools: vec![ToolDef {
            name: "test".into(),
            unit: Unit::Mm,
            min: -10.0,
            max: 10.0,
            vertices: vec![12, 13],
            weights: vec![1.0, 1.0],
            pivot: PivotDef::Centroid,
            axis: AxisDef::Fixed([1.0, 0.0, 0.0]),
        }],
    }
}

fn positions() -> Vec<f32> {
    (0..14)
        .flat_map(|i| [1.0, -0.0, i as f32 * 0.001])
        .collect()
}

fn edits(value: f64) -> [ToolEdit; 1] {
    [ToolEdit {
        tool: "test".into(),
        value,
    }]
}

#[test]
fn seams_move_together_and_first_copy_is_the_rig_position() {
    let mut positions = positions();
    let original = positions[36..39].to_vec();
    positions.extend(&original);
    // İkinci kopya tolerans içinde farklı olabilir; ilk konum ortalamayla değişmemeli.
    positions.extend([
        f32::from_bits(original[0].to_bits() + 1),
        original[1],
        original[2],
    ]);
    let mut indices: Vec<_> = (0..14).collect();
    indices.extend([12, 12]);
    let map = GlbMap::new(indices, 14).unwrap();
    let rig = rig();
    let base = map.rig_positions_for(&rig, &positions).unwrap();
    assert_eq!(
        base[12],
        original.iter().map(|&x| f64::from(x)).collect::<Vec<_>>()[..]
    );
    let engine = NoseEngine::new(rig, base).unwrap();
    assert_eq!(map.affected_glb(&engine), [12, 13, 14, 15]);
    let out = map.deform(&engine, &positions, &edits(2.0)).unwrap();
    assert_eq!(&out[0..3], &out[6..9]);
    for (slot, &index) in map.affected_glb(&engine).iter().enumerate() {
        assert_eq!(
            out[3 * slot].to_bits(),
            ((f64::from(positions[3 * index as usize]) + 0.002) as f32).to_bits()
        );
        assert_eq!(out[3 * slot + 1].to_bits(), (-0.0_f32).to_bits());
        assert_eq!(
            out[3 * slot + 2].to_bits(),
            positions[3 * index as usize + 2].to_bits()
        );
    }
}

#[test]
fn zero_edits_preserve_original_f32_bits_including_signed_zero() {
    let positions = positions();
    let rig = rig();
    let map = GlbMap::new((0..14).collect(), 14).unwrap();
    let engine = NoseEngine::new(
        rig.clone(),
        map.rig_positions_for(&rig, &positions).unwrap(),
    )
    .unwrap();
    let expected: Vec<_> = positions[36..42].iter().map(|x| x.to_bits()).collect();
    for edits in [&[][..], edits(-0.0).as_slice()] {
        assert_eq!(
            map.deform(&engine, &positions, edits)
                .unwrap()
                .iter()
                .map(|x| x.to_bits())
                .collect::<Vec<_>>(),
            expected
        );
    }
}

#[test]
fn delta_is_added_in_f64_before_the_single_f32_rounding() {
    let positions = positions();
    let rig = rig();
    let map = GlbMap::new((0..14).collect(), 14).unwrap();
    let engine = NoseEngine::new(
        rig.clone(),
        map.rig_positions_for(&rig, &positions).unwrap(),
    )
    .unwrap();
    let delta = 2.0_f64.powi(-24) + 2.0_f64.powi(-48);
    let out = map
        .deform(&engine, &positions, &edits(delta * 1000.0))
        .unwrap();
    assert_eq!(out[0].to_bits(), (1.0_f32).to_bits() + 1);
    assert_eq!((1.0_f32 + delta as f32).to_bits(), 1.0_f32.to_bits());
}

#[test]
fn invalid_rig_vertex_counts_are_rejected_before_allocation() {
    assert_eq!(MAX_RIG_VERTICES, 10_000_000);
    for count in [0, MAX_RIG_VERTICES + 1, u32::MAX as usize] {
        assert_eq!(
            GlbMap::new(vec![], count).unwrap_err().code(),
            "invalid_mapping"
        );
    }
}

#[test]
fn invalid_mapping_lengths_indices_nonfinite_positions_and_seams_are_rejected() {
    assert_eq!(
        GlbMap::new(vec![14], 14).unwrap_err().code(),
        "invalid_mapping"
    );
    assert_eq!(
        GlbMap::new(vec![0], 0).unwrap_err().code(),
        "invalid_mapping"
    );
    let map = GlbMap::new((0..14).collect(), 14).unwrap();
    let positions = positions();
    let rig = rig();
    let engine = NoseEngine::new(
        rig.clone(),
        map.rig_positions_for(&rig, &positions).unwrap(),
    )
    .unwrap();
    for count in [0, 1, 40, 41, 43, 45] {
        let bad = vec![0.0; count];
        assert_eq!(
            map.rig_positions(&bad).unwrap_err().code(),
            "invalid_mapping"
        );
        assert_eq!(
            map.deform(&engine, &bad, &[]).unwrap_err().code(),
            "invalid_mapping"
        );
    }
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut bad = positions.clone();
        bad[0] = value;
        assert_eq!(
            map.rig_positions(&bad).unwrap_err().code(),
            "invalid_mapping"
        );
        assert_eq!(
            map.deform(&engine, &bad, &[]).unwrap_err().code(),
            "invalid_mapping"
        );
    }
    let seam = GlbMap::new(vec![0, 0], 1).unwrap();
    assert!(
        seam.rig_positions(&[0.0, 0.0, 0.0, 0.9e-6, 0.0, 0.0])
            .is_ok()
    );
    for bad in [
        [0.0, 0.0, 0.0, 1.1e-6, 0.0, 0.0],
        [0.0, 0.0, 0.0, 0.8e-6, 0.8e-6, 0.0],
    ] {
        assert_eq!(
            seam.rig_positions(&bad).unwrap_err().code(),
            "invalid_mapping"
        );
    }
    let wrong_count = GlbMap::new((0..14).collect(), 15).unwrap();
    assert_eq!(
        wrong_count
            .deform(&engine, &positions, &[])
            .unwrap_err()
            .code(),
        "invalid_mapping"
    );
}

#[test]
fn missing_vertices_are_allowed_only_when_no_tool_or_landmark_uses_them() {
    let rig = rig();
    let positions = positions();
    let map = GlbMap::new((0..14).collect(), 15).unwrap();
    let base = map.rig_positions_for(&rig, &positions).unwrap();
    assert_eq!(base[14], [0.0; 3]);
    assert!(base.iter().flatten().all(|x| x.is_finite()));
    let engine = NoseEngine::new(rig.clone(), base.clone()).unwrap();
    assert!(map.deform(&engine, &positions, &edits(1.0)).is_ok());
    for tool_weight in [0.0, 1.0] {
        let mut bad = rig.clone();
        bad.tools[0].vertices.push(14);
        bad.tools[0].weights.push(tool_weight);
        assert_eq!(
            map.validate_rig(&bad).unwrap_err().code(),
            "invalid_mapping"
        );
        assert_eq!(
            map.rig_positions_for(&bad, &positions).unwrap_err().code(),
            "invalid_mapping"
        );
        let engine = NoseEngine::new(bad, base.clone()).unwrap();
        assert_eq!(
            map.deform(&engine, &positions, &[]).unwrap_err().code(),
            "invalid_mapping"
        );
    }
    let mut bad = rig.clone();
    // Sıfır barycentric katsayıya ait köşe de landmark tarafından kullanılır.
    bad.landmarks.get_mut("glabella").unwrap().vertices[2] = 14;
    assert_eq!(
        map.validate_rig(&bad).unwrap_err().code(),
        "invalid_mapping"
    );
    let empty = GlbMap::new(vec![], 15).unwrap();
    assert_eq!(
        empty.validate_rig(&rig).unwrap_err().code(),
        "invalid_mapping"
    );
}
