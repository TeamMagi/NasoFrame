//! Video karesi hazırlama: yön düzeltmesi (döndürme), içsel/kamera dönüşümü ve gri tonlama.
//!
//! Piksel `(i, j)` merkezi `(i + 0.5, j + 0.5)` noktasıdır (bkz. `naso_render::Camera`).
//! Saat yönünde 90° dönüşte sürekli koordinat `(u, v)` → `(H − v, u)` olur; ayrık piksel
//! `(i, j)` → `(H − 1 − j, i)`; yeni boyut `(H, W)`.

use naso_render::Camera;

use crate::error::RefineError;

/// Satır öncelikli gri görüntüyü `quarter_turns_cw` (mod 4) çeyrek tur saat yönünde döndürür.
///
/// `(döndürülmüş piksel, yeni genişlik, yeni yükseklik)` döner. Uzunluk `width·height`
/// değilse en az uzunluk kadar okunur; çağıran uzunluğu doğrulamalıdır.
pub fn rotate_gray(
    image: &[f32],
    width: u32,
    height: u32,
    quarter_turns_cw: u8,
) -> (Vec<f32>, u32, u32) {
    let mut data = image.to_vec();
    let (mut w, mut h) = (width as usize, height as usize);
    for _ in 0..(quarter_turns_cw % 4) {
        // (i, j) -> (h - 1 - j, i); yeni genişlik h, yeni yükseklik w.
        let mut out = vec![0.0f32; data.len()];
        for j in 0..h {
            for i in 0..w {
                out[i * h + (h - 1 - j)] = data[j * w + i];
            }
        }
        data = out;
        std::mem::swap(&mut w, &mut h);
    }
    (data, w as u32, h as u32)
}

/// İçselleri `quarter_turns_cw` çeyrek tur saat yönünde döndürülmüş görüntüye taşır.
///
/// `(fx, fy, cx, cy, yeni_genişlik, yeni_yükseklik)` döner. Bir çeyrek turda
/// `fx' = fy`, `fy' = fx`, `cx' = H − cy`, `cy' = cx`.
pub fn rotate_intrinsics(
    fx: f64,
    fy: f64,
    cx: f64,
    cy: f64,
    width: u32,
    height: u32,
    quarter_turns_cw: u8,
) -> (f64, f64, f64, f64, u32, u32) {
    let (mut fx, mut fy, mut cx, mut cy) = (fx, fy, cx, cy);
    let (mut w, mut h) = (width, height);
    for _ in 0..(quarter_turns_cw % 4) {
        (fx, fy, cx, cy) = (fy, fx, f64::from(h) - cy, cx);
        std::mem::swap(&mut w, &mut h);
    }
    (fx, fy, cx, cy, w, h)
}

/// Kamerayı, görüntüsü `quarter_turns_cw` çeyrek tur saat yönünde döndürülmüş kameraya çevirir.
///
/// Kamera ekseni: `x' = −y`, `y' = x`, `z' = z`; yani yeni dönüşün satırları
/// `(−r_aşağı, r_sağ, r_ileri)`, öteleme aynı biçimde güncellenir.
pub fn rotate_camera(cam: &Camera, quarter_turns_cw: u8) -> Camera {
    let mut out = cam.clone();
    for _ in 0..(quarter_turns_cw % 4) {
        let (fx, fy, cx, cy, w, h) =
            rotate_intrinsics(out.fx, out.fy, out.cx, out.cy, out.width, out.height, 1);
        let r = out.rotation;
        let t = out.translation;
        out.rotation = [[-r[1][0], -r[1][1], -r[1][2]], r[0], r[2]];
        out.translation = [-t[1], t[0], t[2]];
        (out.fx, out.fy, out.cx, out.cy, out.width, out.height) = (fx, fy, cx, cy, w, h);
    }
    out
}

/// Satır öncelikli RGB8 görüntüyü 0..1 aralığında Rec.709 luma gri görüntüsüne çevirir.
pub fn rgb8_to_gray(rgb: &[u8], width: u32, height: u32) -> Result<Vec<f32>, RefineError> {
    let pixels = width as usize * height as usize;
    if rgb.len() != pixels * 3 {
        return Err(RefineError::ImageSize {
            view: 0,
            expected: pixels * 3,
            got: rgb.len(),
        });
    }
    Ok(rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|p| {
            (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])) / 255.0
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(w: u32, h: u32) -> Vec<f32> {
        (0..w * h).map(|v| v as f32).collect()
    }

    #[test]
    fn rotate_cw90_known_values() {
        // 3x2: [0 1 2; 3 4 5] -> CW90 2x3: [3 0; 4 1; 5 2]
        let (out, w, h) = rotate_gray(&sample(3, 2), 3, 2, 1);
        assert_eq!((w, h), (2, 3));
        assert_eq!(out, vec![3.0, 0.0, 4.0, 1.0, 5.0, 2.0]);
    }

    #[test]
    fn four_turns_identity_and_inverse() {
        let img = sample(5, 3);
        let mut cur = (img.clone(), 5, 3);
        for _ in 0..4 {
            cur = rotate_gray(&cur.0, cur.1, cur.2, 1);
        }
        assert_eq!(cur, (img.clone(), 5, 3));
        let a = rotate_gray(&img, 5, 3, 1);
        let b = rotate_gray(&a.0, a.1, a.2, 3);
        assert_eq!(b, (img.clone(), 5, 3));
        assert_eq!(rotate_gray(&img, 5, 3, 4), (img.clone(), 5, 3));
        let r180 = rotate_gray(&img, 5, 3, 2);
        assert_eq!((r180.1, r180.2), (5, 3));
        assert_eq!(r180.0[0], img[14]);
    }

    #[test]
    fn size_swap() {
        let (_, w, h) = rotate_gray(&sample(4, 7), 4, 7, 1);
        assert_eq!((w, h), (7, 4));
        let (_, w, h) = rotate_gray(&sample(4, 7), 4, 7, 3);
        assert_eq!((w, h), (7, 4));
        let (.., w, h) = rotate_intrinsics(1.0, 2.0, 3.0, 4.0, 8, 6, 1);
        assert_eq!((w, h), (6, 8));
    }

    #[test]
    fn intrinsics_four_turns_identity() {
        let r = rotate_intrinsics(1500.0, 1400.0, 950.5, 540.25, 1920, 1080, 4);
        assert_eq!(r, (1500.0, 1400.0, 950.5, 540.25, 1920, 1080));
    }

    fn test_camera() -> Camera {
        let mut cam = Camera::look_at(
            [0.1, 0.2, -0.6],
            [0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            0.8,
            64,
            48,
        );
        cam.fy = cam.fx * 1.1;
        cam.cx += 3.3;
        cam.cy -= 2.1;
        cam
    }

    #[test]
    fn rotate_camera_projection_consistent() {
        let cam = test_camera();
        for turns in 0..4u8 {
            let rot = rotate_camera(&cam, turns);
            rot.validate().unwrap();
            let mut seed = 12345u64;
            let mut next = || {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ((seed >> 11) as f64 / (1u64 << 53) as f64) - 0.5
            };
            for _ in 0..200 {
                let p = [next() * 0.3, next() * 0.3, next() * 0.3];
                let (uv, _) = cam.project(p).unwrap();
                let (u, v) = (uv[0], uv[1]);
                let (w, h) = (f64::from(cam.width), f64::from(cam.height));
                let expected = match turns {
                    0 => [u, v],
                    1 => [h - v, u],
                    2 => [w - u, h - v],
                    _ => [v, w - u],
                };
                let (got, _) = rot.project(p).unwrap();
                assert!((got[0] - expected[0]).abs() < 1e-9, "turns {turns}");
                assert!((got[1] - expected[1]).abs() < 1e-9, "turns {turns}");
            }
        }
    }

    #[test]
    fn rotate_camera_four_turns_identity() {
        let cam = test_camera();
        let back = rotate_camera(&cam, 4);
        assert_eq!(back, cam);
        let a = rotate_camera(&rotate_camera(&cam, 1), 3);
        assert_eq!(a.width, cam.width);
        assert!((a.cx - cam.cx).abs() < 1e-12);
        for i in 0..3 {
            for j in 0..3 {
                assert!((a.rotation[i][j] - cam.rotation[i][j]).abs() < 1e-12);
            }
            assert!((a.translation[i] - cam.translation[i]).abs() < 1e-12);
        }
    }

    #[test]
    fn gray_rec709() {
        let g = rgb8_to_gray(&[255, 0, 0, 0, 255, 0, 0, 0, 255, 255, 255, 255], 2, 2).unwrap();
        assert!((g[0] - 0.2126).abs() < 1e-6);
        assert!((g[1] - 0.7152).abs() < 1e-6);
        assert!((g[2] - 0.0722).abs() < 1e-6);
        assert!((g[3] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn gray_rejects_bad_length() {
        assert!(matches!(
            rgb8_to_gray(&[0; 5], 2, 1),
            Err(RefineError::ImageSize {
                expected: 6,
                got: 5,
                ..
            })
        ));
    }
}
