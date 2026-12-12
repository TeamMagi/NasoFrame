//! Sentetik kafa için native yer değiştirme fikstürü.

use naso_nose::{NoseEngine, Rig, ToolEdit};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Golden {
    schema_version: u32,
    template_hash: String,
    affected: Vec<u32>,
    cases: Vec<Case>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    name: String,
    edits: Vec<ToolEdit>,
    displacements_nm: Vec<i64>,
}

fn generate() -> Golden {
    let rig = Rig::from_json(include_str!(
        "../../../web/fixtures/synthetic-head/head.rig.json"
    ))
    .unwrap();
    let base = naso_glb::read_glb(include_bytes!(
        "../../../web/fixtures/synthetic-head/head.glb"
    ))
    .unwrap()
    .mesh
    .positions;
    let engine = NoseEngine::new(rig.clone(), base).unwrap();
    assert_eq!(rig.tools.len(), 6);
    let mut inputs = Vec::new();
    for tool in &rig.tools {
        for (label, value) in [("max", tool.max), ("min", tool.min)] {
            inputs.push((
                format!("{}_{label}", tool.name),
                vec![ToolEdit {
                    tool: tool.name.clone(),
                    value,
                }],
            ));
        }
    }
    inputs.push((
        "all_half_max".to_owned(),
        rig.tools
            .iter()
            .map(|tool| ToolEdit {
                tool: tool.name.clone(),
                value: tool.max / 2.0,
            })
            .collect(),
    ));
    inputs.push((
        "mixed".to_owned(),
        rig.tools
            .iter()
            .enumerate()
            .map(|(i, tool)| ToolEdit {
                tool: tool.name.clone(),
                value: if i % 2 == 0 {
                    tool.max / 2.0
                } else {
                    tool.min / 2.0
                },
            })
            .collect(),
    ));
    inputs.push(("empty".to_owned(), vec![]));
    let cases = inputs
        .into_iter()
        .map(|(name, edits)| {
            let displacements_nm = engine
                .displacements(&edits)
                .unwrap()
                .into_iter()
                .flatten()
                .map(|value| (value * 1e9).round() as i64)
                .collect();
            Case {
                name,
                edits,
                displacements_nm,
            }
        })
        .collect();
    Golden {
        schema_version: 1,
        template_hash: rig.template_hash,
        affected: engine.affected().to_vec(),
        cases,
    }
}

fn bytes(golden: &Golden) -> Vec<u8> {
    let mut json = serde_json::to_vec(golden).unwrap();
    json.push(b'\n');
    json
}

#[test]
fn native_golden() {
    let actual = generate();
    let output = bytes(&actual);
    assert_eq!(output, bytes(&generate()), "üretim deterministik değil");
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../web/fixtures/nose-parity/golden.json");
    if std::env::var("NASO_UPDATE_FIXTURES").as_deref() == Ok("1") {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &output).unwrap();
    }
    let stored = fs::read(&path).expect("golden.json bulunamadı; fikstürü yeniden üretin");
    assert!(stored.ends_with(b"\n") && !stored.contains(&b'\r'));
    let expected: Golden = serde_json::from_slice(&stored).unwrap();
    assert_eq!(expected.schema_version, actual.schema_version);
    assert_eq!(expected.template_hash, actual.template_hash);
    assert_eq!(expected.affected, actual.affected);
    assert_eq!(expected.cases.len(), actual.cases.len());
    for (expected, actual) in expected.cases.iter().zip(&actual.cases) {
        assert_eq!(expected.name, actual.name);
        assert_eq!(
            serde_json::to_value(&expected.edits).unwrap(),
            serde_json::to_value(&actual.edits).unwrap()
        );
        assert_eq!(
            expected.displacements_nm.len(),
            actual.displacements_nm.len()
        );
        for (index, (&a, &b)) in expected
            .displacements_nm
            .iter()
            .zip(&actual.displacements_nm)
            .enumerate()
        {
            assert!(
                a.abs_diff(b) <= 2,
                "{} bileşen {index}: {a} != {b}",
                expected.name
            );
        }
    }
}
