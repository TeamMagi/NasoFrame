use super::*;

pub(crate) fn landmarks(yaw: f64, pitch: f64, roll: f64) -> FaceLandmarks {
    let (sy, cy) = yaw.to_radians().sin_cos();
    let (sp, cp) = pitch.to_radians().sin_cos();
    let (sr, cr) = roll.to_radians().sin_cos();
    let ry = Matrix3::new(cy, 0.0, sy, 0.0, 1.0, 0.0, -sy, 0.0, cy);
    let rx = Matrix3::new(1.0, 0.0, 0.0, 0.0, cp, -sp, 0.0, sp, cp);
    let rz = Matrix3::new(cr, -sr, 0.0, sr, cr, 0.0, 0.0, 0.0, 1.0);
    let r = ry * rx * rz;
    let mut points = vec![[0.0; 3]; 468];
    for (index, _, canonical) in CANONICAL {
        let p = 20.0 * r * Vector3::from(canonical) + Vector3::new(400.0, -300.0, 50.0);
        points[index] = [p.x as f32, -p.y as f32, -p.z as f32];
    }
    FaceLandmarks {
        points,
        presence: 1.0,
    }
}

#[test]
fn bilinen_donusler_yarim_derece_icinde_bulunur() {
    for yaw in [-90.0, -60.0, -30.0, 0.0, 30.0, 60.0, 90.0] {
        for pitch in [-45.0, -20.0, 0.0, 20.0] {
            for roll in [-20.0, 0.0, 15.0] {
                let pose = head_pose(&landmarks(yaw, pitch, roll)).unwrap();
                assert!((pose.yaw_deg - yaw).abs() < 0.5);
                assert!((pose.pitch_deg - pitch).abs() < 0.5);
                assert!((pose.roll_deg - roll).abs() < 0.5);
            }
        }
    }
}

#[test]
fn burun_hareketi_yaw_ve_pitch_isaretlerini_dogrular() {
    let neutral = landmarks(0.0, 0.0, 0.0);
    let left_turn = landmarks(30.0, 0.0, 0.0);
    let down = landmarks(0.0, 20.0, 0.0);
    assert!(left_turn.points[4][0] > neutral.points[4][0]);
    assert!(head_pose(&left_turn).unwrap().yaw_deg > 0.0);
    assert!(down.points[4][1] > neutral.points[4][1]);
    assert!(head_pose(&down).unwrap().pitch_deg > 0.0);
}

#[test]
fn eksik_sonlu_olmayan_ve_dejenere_noktalar_reddedilir() {
    let mut input = landmarks(0.0, 0.0, 0.0);
    input.points.truncate(467);
    assert!(head_pose(&input).is_none());
    for value in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        let mut input = landmarks(0.0, 0.0, 0.0);
        input.points[4][0] = value;
        assert!(head_pose(&input).is_none());
    }
    let mut input = landmarks(0.0, 0.0, 0.0);
    input.points.fill([12.0; 3]);
    assert!(head_pose(&input).is_none());
    for (i, p) in input.points.iter_mut().enumerate() {
        *p = [i as f32, 2.0 * i as f32, -(i as f32)];
    }
    assert!(head_pose(&input).is_none());
    // Kullanılmayan bir noktanın değeri çözümü etkilemez.
    let mut input = landmarks(0.0, 0.0, 0.0);
    input.points[0][0] = f32::NAN;
    assert!(head_pose(&input).is_some());
}
