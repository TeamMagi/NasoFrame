//! Sentetik kafada kontrol köşelerinin fiziksel birim kabul ölçütleri.

use naso_nose::{AxisDef, NoseEngine, PivotDef, Rig, SurfacePoint, ToolEdit, Unit};

fn point(point: &SurfacePoint, base: &[[f64; 3]]) -> [f64; 3] {
    std::array::from_fn(|axis| {
        point
            .vertices
            .iter()
            .zip(point.bary)
            .map(|(&index, weight)| weight * base[index as usize][axis])
            .sum()
    })
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    std::array::from_fn(|i| a[i] - b[i])
}

fn norm(a: [f64; 3]) -> f64 {
    a.iter().map(|x| x * x).sum::<f64>().sqrt()
}

#[test]
fn every_tool_has_unit_weight_controls_with_correct_physical_effect() {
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
    let engine = NoseEngine::new(rig.clone(), base.clone()).unwrap();
    let landmark = |name: &str| point(&rig.landmarks[name], &base);
    let left = landmark("alar_left")[0];
    let right = landmark("alar_right")[0];
    let middle = (left + right) * 0.5;
    let d0 = (0.125 * (left - right).abs()).max(1e-4);
    for tool in engine.tools() {
        let controls: Vec<usize> = tool
            .vertices
            .iter()
            .zip(&tool.weights)
            .filter_map(|(&index, &weight)| (weight == 1.0).then_some(index as usize))
            .collect();
        assert!(
            !controls.is_empty(),
            "{}: ağırlığı bir kontrol yok",
            tool.name
        );
        for value in [tool.min, tool.min / 2.0, tool.max / 2.0, tool.max] {
            let out = engine
                .apply(&[ToolEdit {
                    tool: tool.name.clone(),
                    value,
                }])
                .unwrap();
            match (tool.unit, &tool.axis) {
                (Unit::Mm, AxisDef::LateralX) => {
                    let positive: Vec<_> = controls
                        .iter()
                        .copied()
                        .filter(|&i| base[i][0] - middle >= d0)
                        .collect();
                    let negative: Vec<_> = controls
                        .iter()
                        .copied()
                        .filter(|&i| base[i][0] - middle <= -d0)
                        .collect();
                    assert!(
                        !positive.is_empty() && !negative.is_empty(),
                        "{}: iki tarafta doygun kontrol yok",
                        tool.name
                    );
                    for &i in &positive {
                        for &j in &negative {
                            let width_change =
                                ((out[i][0] - out[j][0]) - (base[i][0] - base[j][0])) * 1000.0;
                            assert!(
                                (width_change - value).abs() <= 0.05,
                                "{}: genişlik {width_change}, istenen {value}",
                                tool.name
                            );
                        }
                    }
                }
                (Unit::Mm, axis) => {
                    let direction = match axis {
                        AxisDef::Fixed(axis) => *axis,
                        AxisDef::Between { from, to } => sub(landmark(to), landmark(from)),
                        AxisDef::Normal => {
                            let line = sub(landmark("pronasale"), landmark("nasion"));
                            [0.0, line[2], -line[1]]
                        }
                        AxisDef::LateralX => unreachable!(),
                    };
                    let length = norm(direction);
                    for &i in &controls {
                        let delta = sub(out[i], base[i]);
                        let signed_mm = delta
                            .iter()
                            .zip(direction)
                            .map(|(d, a)| d * a / length)
                            .sum::<f64>()
                            * 1000.0;
                        assert!(
                            (signed_mm - value).abs() <= 0.05,
                            "{}: öteleme {signed_mm}, istenen {value}",
                            tool.name
                        );
                        assert!((norm(delta) * 1000.0 - value.abs()).abs() <= 0.05);
                    }
                }
                (Unit::Deg, _) => {
                    assert_eq!(tool.axis, AxisDef::LateralX);
                    let PivotDef::Landmark(name) = &tool.pivot else {
                        panic!("ölçüm noktası pivotu bekleniyor");
                    };
                    let pivot = landmark(name);
                    let mut checked = 0;
                    for &i in &controls {
                        let a = sub(base[i], pivot);
                        let b = sub(out[i], pivot);
                        assert!((norm(a) - norm(b)).abs() < 1e-12, "pivot uzaklığı değişti");
                        if a[1].hypot(a[2]) <= 1e-8 {
                            continue;
                        }
                        // X çevresindeki işaretli açının negatifi pozitif kranial dönüşü verir.
                        let angle = -(a[1] * b[2] - a[2] * b[1])
                            .atan2(a[1] * b[1] + a[2] * b[2])
                            .to_degrees();
                        assert!(
                            (angle - value).abs() <= 0.2,
                            "{}: açı {angle}, istenen {value}",
                            tool.name
                        );
                        checked += 1;
                    }
                    assert!(checked > 0, "dönüş ekseninden uzakta kontrol yok");
                    for &index in &rig.landmarks[name].vertices {
                        assert_eq!(
                            out[index as usize], base[index as usize],
                            "pivot yüzü hareket etti"
                        );
                    }
                }
            }
        }
    }
}
