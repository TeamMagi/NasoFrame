//! Toplanabilir deltalar, bit koruma ve düzenleme hataları.

use naso_nose::{NoseEngine, Rig, ToolEdit};

fn setup() -> NoseEngine {
    let rig = Rig::from_json(include_str!(
        "../../../docs/contracts/rig/synthetic_tiny42.rig.json"
    ))
    .unwrap();
    let mut base = naso_facemodel::synthetic::tiny_model(42)
        .template()
        .to_vec();
    base[0][0] = -0.0;
    NoseEngine::new(rig, base).unwrap()
}

fn bits(points: &[[f64; 3]]) -> Vec<[u64; 3]> {
    points.iter().map(|p| p.map(f64::to_bits)).collect()
}

fn edits(engine: &NoseEngine) -> Vec<ToolEdit> {
    engine
        .tools()
        .iter()
        .enumerate()
        .map(|(i, tool)| ToolEdit {
            tool: tool.name.clone(),
            value: if i % 2 == 0 {
                tool.max * 0.7
            } else {
                tool.min * 0.3
            },
        })
        .collect()
}

#[test]
fn composition_is_bitwise_independent_of_edit_order_and_equals_delta_sum() {
    let engine = setup();
    let edits = edits(&engine);
    let deltas = engine.displacements(&edits).unwrap();
    let result = engine.apply(&edits).unwrap();
    let mut sum = vec![[0.0; 3]; engine.affected().len()];
    for edit in &edits {
        for (acc, delta) in sum
            .iter_mut()
            .zip(engine.displacements(std::slice::from_ref(edit)).unwrap())
        {
            for axis in 0..3 {
                acc[axis] += delta[axis];
            }
        }
    }
    assert_eq!(bits(&sum), bits(&deltas));
    for (&index, delta) in engine.affected().iter().zip(&deltas) {
        for (axis, &delta) in delta.iter().enumerate() {
            let base = engine.base()[index as usize][axis];
            let expected = if delta == 0.0 { base } else { base + delta };
            assert_eq!(result[index as usize][axis].to_bits(), expected.to_bits());
        }
    }
    // Altı aracın 720 permütasyonunun tamamı aynı bitleri vermeli.
    fn permute(engine: &NoseEngine, edits: &mut [ToolEdit], start: usize, expected: &[[u64; 3]]) {
        if start == edits.len() {
            assert_eq!(bits(&engine.apply(edits).unwrap()), expected);
            assert_eq!(
                bits(&engine.displacements(edits).unwrap()),
                bits(&engine.displacements(&super_order(engine, edits)).unwrap())
            );
            return;
        }
        for i in start..edits.len() {
            edits.swap(start, i);
            permute(engine, edits, start + 1, expected);
            edits.swap(start, i);
        }
    }
    fn super_order(engine: &NoseEngine, edits: &[ToolEdit]) -> Vec<ToolEdit> {
        engine
            .tools()
            .iter()
            .map(|tool| {
                edits
                    .iter()
                    .find(|edit| edit.tool == tool.name)
                    .unwrap()
                    .clone()
            })
            .collect()
    }
    permute(&engine, &mut edits.clone(), 0, &bits(&result));
}

#[test]
fn empty_and_zero_edits_preserve_every_base_bit() {
    let engine = setup();
    let zeros: Vec<_> = engine
        .tools()
        .iter()
        .map(|tool| ToolEdit {
            tool: tool.name.clone(),
            value: -0.0,
        })
        .collect();
    for edits in [&[][..], zeros.as_slice()] {
        assert_eq!(bits(&engine.apply(edits).unwrap()), bits(engine.base()));
        assert!(
            engine
                .displacements(edits)
                .unwrap()
                .iter()
                .flatten()
                .all(|&x| x == 0.0)
        );
    }
    let mut rig = Rig::from_json(include_str!(
        "../../../docs/contracts/rig/synthetic_tiny42.rig.json"
    ))
    .unwrap();
    rig.tools.clear();
    let empty = NoseEngine::new(rig, engine.base().to_vec()).unwrap();
    assert!(empty.affected().is_empty());
    assert!(empty.displacements(&[]).unwrap().is_empty());
    assert_eq!(bits(&empty.apply(&[]).unwrap()), bits(empty.base()));
}

#[test]
fn vertices_outside_affected_remain_bitwise_unchanged() {
    let engine = setup();
    assert!(engine.affected().windows(2).all(|pair| pair[0] < pair[1]));
    let result = engine.apply(&edits(&engine)).unwrap();
    let mut unchanged = 0;
    for (index, (&before, &after)) in engine.base().iter().zip(&result).enumerate() {
        if engine.affected().binary_search(&(index as u32)).is_err() {
            assert_eq!(before.map(f64::to_bits), after.map(f64::to_bits));
            unchanged += 1;
        }
    }
    assert!(unchanged > 0);
}

#[test]
fn invalid_edits_have_stable_codes_in_both_entry_points() {
    let engine = setup();
    let tool = &engine.tools()[0];
    let edit = |value| ToolEdit {
        tool: tool.name.clone(),
        value,
    };
    let mut cases = vec![
        (
            vec![ToolEdit {
                tool: "yok".into(),
                value: 0.0,
            }],
            "unknown_tool",
        ),
        (vec![edit(0.0), edit(0.0)], "duplicate_tool"),
    ];
    for value in [
        tool.min - 1e-5,
        tool.max + 1e-5,
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
    ] {
        cases.push((vec![edit(value)], "value_out_of_range"));
    }
    for (edits, code) in cases {
        assert_eq!(engine.displacements(&edits).unwrap_err().code(), code);
        assert_eq!(engine.apply(&edits).unwrap_err().code(), code);
    }
}
